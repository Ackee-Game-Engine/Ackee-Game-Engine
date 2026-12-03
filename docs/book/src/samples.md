# The samples

Every sample but the newest exists in both languages. The two versions share their assets and scene, and CI
checks that they play and render identically. The demo also exists as graphs alone
(`samples/demo_graph`), held to the same check.

| Sample | Rust | C++ | Shows |
|---|---|---|---|
| Spinner | `samples/spinner_rust` | `samples/spinner_cpp` | The smallest module; hot reload |
| Demo (3D) | `samples/demo_rust` | `samples/demo_cpp` | Character controller, physics, pickups, save/load, a skinned animated robot, particles, a HUD (also in graphs: `samples/demo_graph`) |
| Blaster (2D) | `samples/blaster_rust` | `samples/blaster_cpp` | Sprites and sprite animation, a 2D camera, particles, UI text and images, prefabs, seeded randomness, profiling scopes |
| Night market (lights) | `samples/lights_rust` | `samples/lights_cpp` | 500 point and spot lights driven by gameplay code, clustered shading, spot shadows, image-based lighting from an HDR sky, baked light probes, ambient occlusion, TAA |
| Ragdoll playground | `samples/ragdoll_playground_rust` | `samples/ragdoll_playground_cpp` | Powered ragdolls with hit reactions, knockdowns and get-ups, a rope bridge of revolute joints, a motorised prismatic elevator, a CCD bullet gallery, layer-masked bone raycasts, a breakable wall, a soft crate, a crowd drawn from vertex animation textures, a lens flare and a game post effect |
| Graph interop | `samples/graph_interop_rust` | `samples/graph_interop_cpp` | A native component used by visual scripts: graphs calling its function and handling its events, native code calling a graph function, a graph function library, graph modules in a project and a package |
| Net arena | `samples/net_arena_rust` | `samples/net_arena_cpp` | Networked play for up to 16 players: players spawned per client, predicted movement, lag-compensated hitscan, a replicated score, RepNotify pickups, interpolated physics crates, ragdoll deaths by multicast, collision layers |
| Island (terrain) | `samples/terrain_rust` | `samples/terrain_cpp` | A 2 × 2 km streamed heightfield island: CDLOD terrain with four splat layers, height field collisions, grass, bushes and painted palms with impostors, footsteps chosen by the ground underfoot, boulders rolling down the hill, and Blender art: rocks, cliffs, a jetty and a lighthouse |
| Cornell box (GI) | `samples/gi_rust` | `samples/gi_cpp` | Indirect light that follows the scene: a red and green room whose walls bleed their colour, daylight through a door gameplay opens, a sun that swings across the sky, screen-space reflections on a polished floor and a reflection probe for what the screen can't show |
| Showroom (reflections) | `samples/showroom_rust` | `samples/showroom_cpp` | Hardware ray-traced reflections: two mirrors facing each other, a chrome sphere showing the whole hall, a walking robot reflected in the pose it is in, puddles that fill and drain, and the same scene falling back to the screen-space trace on a GPU without ray queries |
| Warehouse (GPU-driven) | `samples/warehouse_rust` | `samples/warehouse_cpp` | 20,000 crates, drums and pipe bundles on 1,000 racks, culled and drawn one meshlet at a time by the GPU: per-meshlet frustum, cone and two-phase occlusion culling down a long aisle, mesh shaders where the GPU has them, conveyors carrying crates, a forklift on a replay and a fly-through camera |
| Gallery (virtual geometry) | `samples/gallery_rust` | `samples/gallery_cpp` | Sixteen statues of a quarter of a million triangles each, streamed a page at a time and drawn at whatever detail the frame can resolve: a cluster DAG cut on the GPU, a visibility buffer shaded once a pixel, statues turning on their pedestals and a spot light sweeping the hall |
| Villa (photoreal) | `samples/villa_rust` | `samples/villa_cpp` | Palladio's La Rotonda at golden hour under a computed sky, modelled in Blender: volumetric shafts through an Ionic portico, soft and contact shadows from a four-degree sun, the glTF material extensions one prop at a time, a rect light in the oculus and an IES downlight indoors, a render volume that takes two stops off on the way in, and a physical camera pulling focus |
| Character studio | `samples/character_rust` | `samples/character_cpp` | A skinned figure under portrait lighting: a procedural body and face with baked base colour, normal, roughness and occlusion maps, alpha-cut hair, image-based lighting from a studio HDR, three shadowing spot lights, ambient occlusion and TAA, and a turntable camera |
| Portrait (digital humans) | `samples/portrait_rust` | `samples/portrait_cpp` | A character built in the creator and baked into the repository: a synthesised facial performance, a look-at that keeps her head and eyes on the lens, a wardrobe of material variants, a stroll onto a sloped lawn with foot IK and footstep notifies, strand hair simulated on the CPU, a cloth-painted dress and a ragdoll knockdown that ends in a get-up |
| Seasons (weather and time of day) | `samples/seasons_rust` | `samples/seasons_cpp` | A day on an island at sixty times: a scripted forecast of clear, rain, storm, clearing and snow through the `*.weather.ron` presets, a sun and a moon turned by the clock, keyframed light probes blended across the day, volumetric rain and snow, wet ground and settling snow, a wind field with a lee behind the hut that the hair and the skirt drop in, seeded bolts with thunder delayed by distance, looping ambience beds driven by the state, and footsteps chosen by what is underfoot |
| Import gallery (asset import) | `samples/import_gallery_rust` | `samples/import_gallery_cpp` | A small gallery built from files other tools wrote and the import pipeline brought in: an FBX plinth in centimetres with Z up carrying a `UCX_` hull and a `_LOD1`, an OBJ with a PBR MTL, a meshopt-compressed glTF, and a Poly Haven texture set with a DirectX normal map made into a material; the sources and what the import wrote committed side by side |
| Tower (navigation) | `samples/nav_tower_rust` | `samples/nav_tower_cpp` | Three kinds of agent chasing a target through a two-storey building: a walker that takes the stair and drops off the balcony, a brute too wide for the stair that rides a lift switched on while its car stands at a floor, a wisp that flies, a pond that costs more to wade, and a door that rebuilds the navigation when it opens |
| Hound (behaviour) | `samples/hound_rust` | `samples/hound_cpp` | A hound that is a behaviour graph: it walks between two posts, goes to look where it heard the player sprint, chases what it sees round a mill that blocks its sight and bites what it catches, with three seconds of memory |
| Buggy (vehicles) | `samples/buggy_rust` | `samples/buggy_cpp` | A buggy on the island's beach road: the physics' vehicle with sphere-cast wheels, an automatic gearbox and a handbrake, its wheels drawn where the physics puts them, a synthesized engine that backfires on gear changes, tyre and skid sounds and a thump when it lands |
| Highlands (procedural terrain) | `samples/highlands_rust` | `samples/highlands_cpp` | An 8 × 8 km valley none of whose tiles are committed: a generator graph of ridged mountains worn by rain (hydraulic erosion) and rock falls and cut by streams, a river network traced from the water routed over the whole valley, with water in the main river, a road levelled along it and laid as a mesh from its spline, ground painted by slope, height, flow and biome, a pine forest scattered into the tiles, ferns grown around the walker at runtime, and the biome and the ferns underfoot read by gameplay |
| Harbour (water) | `samples/harbour_rust` | `samples/harbour_cpp` | A harbour of boxes and water: an ocean inside and beyond a breakwater whose waves follow the weather, a river running down its channel into it, two boats moored on rope, a dinghy to push, a sailor who walks off the quay and swims, and a storm the harbour master calls in that raises the sea |
| Platformer (2D) | `samples/platformer_rust` | `samples/platformer_cpp` | A level of tiles painted by rule, a skeletal hero who runs and jumps as a 2D character and takes coins by emptying their tiles, a crate and 2D lights (see [2D](two-d.md)) |
| Reach (graph probe) | `samples/reach_rust` | `samples/reach_cpp` | A probe that spawns and parents a child, pushes a crate and reads a ray's hit, the crate's velocity and position and its children into globals; `samples/reach_graph` does the same in a graph, and the three reports must agree (see [Visual scripting](visual-scripting.md)) |
| Fire and smoke (effects) | `samples/fire_smoke_rust` | `samples/fire_smoke_cpp` | A camp fire that is one effect of module stacks: flames whose particles light the stones round them through the clustered lights, smoke a CPU module swirls through the graph VM on the fixed step, and embers with a GPU module, with a stoker throwing a shower on the beat (see [Particles](particles.md)) |
| Swarm (data and systems) | `samples/swarm_rust` | `samples/swarm_cpp` | Thousands of flocking agents written entirely as data components and systems: hatched and caught through commands, steered across the workers in parallel pieces, counted in a module resource the scene sets, and a player written as a behaviour that steers through them and writes its own data component (see [Data and systems](data-and-systems.md)) |
| Sentry (state graphs) | `samples/sentry_rust` | `samples/sentry_cpp` | A sentry whose machine is a state graph (`ai/sentry.states.ron`) run by the engine's state-graph runner in `samples/sentry_graph`, and written by hand in both SDKs, following the runner's step exactly; the three report the same numbers (see [Behaviour](behaviour.md)) |
| Dissolve (material graphs) | `samples/dissolve_rust` | `samples/dissolve_cpp` | Shapes burned away and back by a material graph (`materials/dissolve.matgraph.ron`): noise over the world position against the global material parameter `dissolve`, cut out below it and glowing just above, with gameplay setting only that one value (see [Appearance](appearance.md)) |
| Panning water (material graphs) | `samples/panning_water_rust` | `samples/panning_water_cpp` | Water drawn by a material graph (`materials/water.matgraph.ron`) whose normals pan with the game's time, and buoys bobbing on it (see [Your first game: materials](first-game/materials.md)) |
| Breachline (FPS, work in progress) | `samples/breachline_rust` | not yet | A whole small game: a main menu with New Game, Continue and Load, a pause menu with save slots, an options menu with rebindable keys, graphics settings, window size and a render resolution apart from the window's, all clickable; mouse look, three weapons, four kinds of machine and a boss, a HUD with a compass, checkpoints |
| Fogbound (cel-shaded wave survival) | [OppositeMusical/Fogbound](https://github.com/OppositeMusical/Fogbound) (its own repository) | not yet | A whole game drawn with the engine's toon shading and ink outlines: three maps built in the editor, waves of seven creature kinds and a boss, twelve guns, an axe, six throwables and six wonder weapons (three earned with map quests, three from a Lost & Found crate), perks bought from tonic machines, a twenty-node upgrade tree, four difficulties, and a weather schedule that turns dusk into rain, storm, fog and snow as the waves go on; every model, texture, animation, icon and sound made in Blender |

Two more show tools rather than games: `samples/level_tools_extension` (Rust) and
`samples/level_tools_extension_cpp` (C++) are an editor extension, a panel, an inspector, a gizmo
and menu items for a spawner component ([Editor extensions](editor-extensions.md)), and
`samples/assistant_sessions` holds recorded assistant sessions over the MCP server
([Assistants](assistants.md)).

## The starter templates

Four small games that [`ackee new --template`](first-game/index.md) makes projects from, each in
C++, Rust and graphs: `samples/starter_<template>_cpp`, `_rust` and `_graph`, sharing their
levels in `samples/starter_assets`. CI holds the three languages of each to the same report and
the same picture, packaged too (`samples/parity.toml`).

| Template | Shows |
|---|---|
| [`fps`](first-game/fps.md) | Mouse look, a character controller, hitscan rays, health as an attribute and damage as an effect, a magazine and a reload, a round clock, a HUD |
| [`third_person`](first-game/third-person.md) | A `Follow` camera rig, a dodge paid for in stamina, a sword's sphere query, enemies that chase and bite, the mannequin's clips |
| [`top_down`](first-game/top-down.md) | An `Orbit` camera rig, twin-stick aiming, projectiles moved by gameplay and found by their sensors, waves at the gates |
| [`survival`](first-game/survival.md) | Local co-op with a second pad joining, a day and night, a fuel attribute burning down through a periodic effect, trees to chop, shades that drain the fire |

### The starter pack

`samples/starter_assets` is also the engine's CC0 **starter pack**, which the templates are
dressed in and the editor's Library tab lists ([The starter pack](editor.md#the-starter-pack)):
twelve models made in Blender from code (among them a mannequin rigged with Idle, Walk, Run,
Attack and Hit clips), sixteen textures, fourteen sounds, sixteen materials, five particle
effects and eight prefabs, about 1.9 MB in all, catalogued in `pack.ron`. Its `LICENSES.md` says
how each was made; the scripts are in `tools/blender_art/starter`.

## Demo

```bash
target/debug/ackee run samples/demo_rust
```

WASD or arrows to move, Space to jump, Q/E to orbit the camera, F5 quick save, F9 quick load.
Collect all six pickups; walk into crates to push them. The player is a skinned glTF robot that
blends between Idle, Walk and Wave animations.

Components: `PlayerController`, `CameraFollow`, `Pickup`, `ScoreManager`.
Assets: `samples/demo_assets`.

`samples/demo_graph` is the same game with the four components written as graphs
(`samples/demo_graph/graphs`), and no C++ or Rust:

```bash
target/debug/ackee run samples/demo_graph
```

## Blaster

```bash
target/debug/ackee run samples/blaster_cpp
```

Arrows or WASD to fly, Space to fire, R to restart after game over. Asteroids come faster the
longer you survive.

Components: `Ship`, `Asteroid`, `Laser`, `Spawner`, `Hud`.
Assets: `samples/blaster_assets`. Since Phase 71 the sprites are modelled and lit in Blender and
rendered orthographically into sprite sheets by `tools/blender_art/blaster` (its README makes them
again; the committed sheets are the reference): the ship with three frames of thrust, three
asteroids with eight frames of tumble each (`Asteroid` picks a row from where it spawned), a
pulsing bolt, a fireball behind the explosion's sparks, the sparks' smoke flipbook and a nebula of
glowing gas and dust. The ship and the asteroids name normal maps for Phase 58c's 2D lights, and
a pickup's sheet waits for the game to have pickups. It is still a 2D game, and the recorded
session replays to the report it always did. The sounds are generated by
`cargo run -p ackee_engine --example make_blaster_assets`; `LICENSES.md` lists every file.

## Night market

```bash
target/debug/ackee run samples/lights_rust
```

![The night market](images/night_market.png)

A market street at night, seen from a slowly circling camera. 480 paper lanterns hang on strings
over the aisle, each a point light whose `Flicker` component varies its intensity like a flame,
and every stall has a spot light with a shadow over its counter. Since Phase 71 it is built from
Blender art (`tools/blender_art/market`): timber stalls under striped canvas awnings, with crates,
produce, a charcoal grill and a signboard painted for the sample; ribbed paper lanterns whose paper
glows in their colour, hung from strings tied to cables along the rows of stalls, with festoon
bulbs; enamelled stall lamps; and a square of granite setts. `samples/lights_assets/LICENSES.md`
lists every file. The moonlit sky
(`sky/night.hdr`) lights the scene through image-based lighting, and a light probe volume
(`lighting/market.probes`) adds the light bouncing between the stalls and the ground.

Components: `Flicker` (reads the entity's `PointLight` or `SpotLight` intensity when play begins,
then sets it each frame through reflection) and `CameraOrbit`.
Assets: `samples/lights_assets`. `tools/generate_market.py` writes `level.ron` and the sky; after
changing the scene, bake the probes again with `target/debug/ackee bake samples/lights_rust`
(about nine minutes with this many lights).

On the Downlevel tier (WebGL2-class GPUs) the renderer shades the 256 lights nearest the camera.
Frame times for 1000 visible lights are in `docs/perf.md`.

## Ragdoll playground

```bash
target/debug/ackee run samples/ragdoll_playground_rust
```

A/D and W/S (or the arrows) aim, Space shoots a ball, K knocks every dummy down and G gets
them up. The three dummies are the demo's robot with a generated ragdoll in powered mode
(`ragdoll: Some((mode: Powered, strength: 0.6, balance: 0.5))` in the scene): a shot finds the
bone it will hit with `raycast_bone`, puts the body above the spine into ragdoll for a moment
and gives the bone an impulse, so the dummy flinches and recovers; a knockdown drops the whole
body, and after a couple of seconds the dummy gets up with the clip that matches how it lies
(the robot has `GetUpFront` and `GetUpBack` clips) and goes back to powered. A rope bridge of
six planks on revolute joints carries a crate (the last plank hangs from both posts through a
collider-only child with the second joint), a prismatic elevator rides up and down on a
position motor retargeted by `set_joint_motor_target`, and a cannon fires 6 cm balls at 200
m/s into a 4 cm screen with continuous collision detection; the `tunneled` global stays 0.

Components: `Shooter`, `Dummy`, `Elevator`, `Cannon`, `Wrecker` (strikes the breakable wall once), `Jelly` (tosses the soft crate and reports its volume) and `Spectators` (sets the crowd of twelve robots waving three seconds in and deepens the dusk post effect, Phase 63). Assets: `samples/ragdoll_playground_assets`
(the robot comes from `cargo run -p ackee_engine --example make_demo_assets`, which writes it
for both the demo and the playground). The aim uses sines and cosines rather than quaternion
rotation so both languages compute the same bits, and the parity report carries a hash of every
dummy's bone poses.

## Net arena

```bash
target/debug/ackee run samples/net_arena_rust --listen 0.0.0.0:7777
```
```bash
target/debug/ackee run samples/net_arena_cpp --connect 127.0.0.1:7777
```

W/S move, A/D strafe, the arrows (or Q/E) turn, Space shoots. Run it without `--listen` or
`--connect` to play alone, with `--server` for a dedicated server, or pick **Listen server +
clients** in the editor's Network panel. The two languages share a module name (`net_arena`),
so a C++ server takes Rust clients and the other way round.

`GameMode` spawns a player prefab for every client that joins (`on_client_connected`, then
`net_spawn` owned by that client) and one for the local player when playing alone or hosting.
`Player` runs in `on_fixed_tick` on the server with its owner's input and, predicted, on the
owning client; other clients show it interpolated. It moves with a character controller and
shoots through a `server` RPC, so the server judges the shot where the shooter saw its target.
Four hits kill: the shooter scores (a replicated property), and the `die` multicast turns the
victim's robot body into a ragdoll on every machine. The body is a child entity that is not
replicated, so each machine ragdolls its own copy. Three seconds later the server puts the
player back at its spawn point, which clients snap to, and the RepNotify on `dead` stands the
body up again. `Pickup` gems give a point and some health, and tell clients they were taken or
came back through a RepNotify function. The crates in the middle are replicated rigid bodies
that shots knock about and clients show interpolated.

The project's `[physics.layers]` put the arena, crates and players on named layers and leave
the ragdoll bones on `default`: bones fall on the floor but pass through players, and shots
cast only against the named layers, so they hit the capsule rather than the robot inside it.
Directions come from sines and cosines rather than quaternion rotation, so both languages
compute the same bits.

Components: `GameMode`, `Player`, `Pickup`, `ArenaCamera`. Assets: `samples/net_arena_assets`.

## Island

```bash
target/debug/ackee run samples/terrain_rust
```

WASD or arrows to walk, Space to jump, Q/E to orbit the camera. A two-kilometer island of
8 × 8 terrain tiles: a beach that rises into grassy hills and bare rock, grass in the meadows,
palms with collisions on the gentler ground, and six boulders that roll down the hillside and
start again from the top when they stop or reach the sea.

Only the tiles around the camera and the walker are in memory (`load_radius` 400 m,
`tile_budget` 24), and the ones the walker could touch get their height field collider before
physics runs, so the ground under it is always there. The heads-up display names the layer
underfoot and the height of the ground below it, both read with the terrain queries
([ABI 1.8](reference/abi.md)): `Walker` picks its footstep sound from `terrain_layer_at` — sand,
grass, or rock for the gravelly dirt of the upper slopes — and `IslandCamera` keeps itself above
`terrain_height_at` so a hill never comes between it and the walker.

**The far field (Phase 77).** `samples/terrain_assets/far_field.ron` is a second scene, a
4 × 4 km world of 256 m cells built from the island's art by
`cargo run -p ackee_engine --example make_far_field`: ground squares, cliffs, rocks with
impostors, boulders, lighthouses whose lamps are on a `night` data layer, and 10,240 palms and
bushes painted as instanced foliage. Its ground and props stream in a `main` grid layer within
640 m and its boulders in a `detail` layer within 192 m, and everything farther is drawn as HLOD
(see [Long views](far-field.md)). It has no gameplay of its own: open it in the editor's World
panel, or fly over it with `cargo run --release -p ackee_engine --example far_field_bench`.

Since Phase 71 the island is dressed with Blender art (`tools/blender_art/island`): the four
splat layers wear procedural materials (rippled coral sand, coastal turf, gravelly earth and
lichened volcanic rock, each with normal and roughness maps), the palms are Blender palms with two
coarser levels and an octahedral impostor past 160 m, sea-grape bushes are scattered from the
grass's density map, and sculpted rocks, cliffs on the cap's steep slopes, driftwood, a timber
jetty and a lighthouse with its keeper's ruined cottage stand on the ground. The walk, the long
walk inland and the boulders' slope are kept clear, so the gameplay is what it was.

Components: `Walker`, `IslandCamera`, `Boulder`, `IslandHud`.
Assets: `samples/terrain_assets` (the terrain, its foliage layers and the footsteps are generated
by `cargo run --release -p ackee_engine --example make_terrain_assets`, and `--survey` also
prints a map of the island; the art and the scene's dressing by the scripts in
`tools/blender_art/island`; `LICENSES.md` lists every file).

`replays/walk.ron` is the walk up the beach that `ackee parity` and the tests replay, and
`replays/inland.ron` walks north across the meadows to the rock cap. Frame times for the island
at 1080p with its foliage, on both render tiers, are in `docs/perf.md`.

## Tower

```bash
target/debug/ackee run samples/nav_tower_rust
```

Space sends the target on to its next waypoint; O opens the yard's door. Three agents chase the
red target through a yard and a two-storey building, each on the navigation baked for its size
([Navigation](navigation.md)): the **walker** climbs the stair and jumps down off the balcony (a
`drop` link the bake generated from the ledge), the **brute** is too wide for the stair and
rides the lift, and the **wisp** flies over all of it on a grid of free space. The pond in the
east yard is a `nav_area` that costs four times as much to wade as dry ground.

The lift car switches its `nav_link` on only while it stands at a floor
(`nav_set_link_enabled`), so the brute's path goes up the lift when it can and ends short when
it cannot. The door is despawned when it opens, and `nav_rebuild` rebakes the tiles around it
before the next frame; every seeker re-paths when `nav_path_stale` says its path crossed them.

Components: `Seeker`, `Target`, `Lift`, `Door`. Assets: `samples/nav_tower_assets` (boxes and
primitives only). `replays/tour.ron` is what `ackee parity` and the tests replay; the report
counts each agent's paths, partial paths and links taken.

## Hound

```bash
target/debug/ackee run samples/hound_rust
```

WASD (or the left stick) walks, Shift sprints. The hound in the mill yard is a behaviour graph,
`hound_assets/ai/hound.behaviour.ron` ([Behaviour trees and perception](behaviour.md)), the same
for both languages: a selector over **Chase** (while its blackboard has a `target`: bite when in
reach, otherwise run at where it last saw it, re-pathing every half second), **Investigate**
(while it has a `last_sensed` place: go and look, sniff, settle) and **Patrol** (between its two
posts). Its perception sees in a 140-degree cone that the mill and the shed block, hears the
player's sprinting footfalls fourteen metres off, and remembers for three seconds; it writes the
target and where it last sensed something to the blackboard.

The gameplay modules play the parts the graph hands over: `Player` walks and makes noise, and
`Hound` plays the tree's external `bite` task, which takes a quarter of the player's health; at
none, the player starts again at the gate. Components: `Player`, `Hound`. Assets:
`samples/hound_assets` (boxes and primitives only). `replays/chase.ron` is what `ackee parity`
and the tests replay; the report has the hound's place, whether it hunts or is curious, the
bites and the player's health.

## Sentry

```bash
target/debug/ackee run samples/sentry_graph
```

P (or the pad's south button) pings the sentry. The sentry is a **state graph**
(`sentry_assets/ai/sentry.states.ron`, [State graphs](behaviour.md#state-graphs)) in
`sentry_graph`, and the same machine written by hand in `sentry_rust` and `sentry_cpp`, its twins:
it idles for half a second, patrols (a step every quarter second costs stamina), rests when
resting scores better by the utility's margin (it gives stamina back), and a ping alerts it from
any state; alert, it rests if tired or patrols again after a second. Component (Rust, C++):
`Sentry`. Assets: `samples/sentry_assets`. `replays/patrol.ron` is what `ackee parity` and the
tests replay, and the three report the same state, changes, stamina, patrols, alerts and rests.

## Buggy

```bash
target/debug/ackee run samples/buggy_rust
```

W and S (or the left stick) are the throttle and brake, A and D steer, Space is the handbrake.
The buggy on the island's beach road (`terrain_assets/buggy.ron`, with the island sample's
terrain, sea and sun) is the physics' [vehicle](vehicles.md): four wheels that sphere-cast the
terrain's height field, rear-wheel drive through a five-speed automatic, the handbrake on the
rear wheels. The module hands it the player's input on the fixed step, draws its four wheels
where the physics puts them, follows it with the camera, and plays Phase 40's sounds through
it: the tyres with the speed while on the ground, a skid while any wheel slides and a thump when
it lands from a jump. Its engine is a [synth](procedural-audio.md) (`terrain_assets/engine.synth.ron`,
Phase 64) heard from the car: the module sets its revs and throttle each step and fires its
`backfire` trigger on each gear change.

Components: `Buggy`, `ChaseCamera`. Sounds: `terrain_assets/sounds/tyres_roll.flac`, `tyres_skid.flac` and `land.flac`, made by `scripts/make_vehicle_sounds.py`.
`replays/drive.ron` is what `ackee parity` and the tests replay; the report counts landings,
airborne and skidding frames, the top speed, the gear and the backfires, and hashes the vehicle
and the engine's synth.

## Highlands

```bash
target/debug/ackee run samples/highlands_rust
```

WASD walks, Space jumps, Q and E orbit the camera. The valley is
[procedural terrain](terrain-generation.md): `highlands_assets/terrain/highlands.terrain.ron`
holds a layer stack (the generator graph `highlands.terraingen.ron`, the rivers
`river_0.spline.ron` to `river_2.spline.ron`, the road `road.spline.ron`, the rules
`highlands.rules.ron` and the scatter `forest.scatter.ron`) and the hashes of the 64 tiles it
makes, but not the tiles. The cook builds them, and so does a loose
run the first time it loads the level (about twenty seconds), each checking what it built
against those hashes — the same bytes on every machine. Three biomes come out of the graph: the
valley forest, the moor and the bare tops. Rain wears the mountains (hydraulic erosion), the
water is routed over the whole valley at once, and the three longest streams are rivers carving
their channels; the main one holds water (`river.water.ron`). The road is drawn from its spline
(`mesh: Some(Gltf("terrain/road.spline.ron"))`), and the forest's far pines are octahedral
impostors baked when the level loads.

The walker follows the road north. Every two metres it asks which biome it is in
(`terrain_biome_at`) and how many ferns the forest's runtime scatter layer grows within five
metres (`terrain_scatter_near`); ferns are never stored, so every machine grows the same ones
around the walker. The report records both.

Components: `Walker`, `HighlandsCamera`. The models and the heather texture are made by
`cargo run --release -p ackee_terragen --example make_highlands_assets`, which also traces the
rivers, surveys the road and rewrites the manifest's hashes.

## Harbour

```bash
target/debug/ackee run samples/harbour_rust
```

WASD walks and swims, Space jumps, Q and E orbit the camera. The harbour is boxes and
[water](water.md): `harbour_assets/water/sea.water.ron` is an ocean whose waves follow the
weather, and `river.water.ron` a river falling 2.3 m down its channel between the quays. Two
boats lie moored to bollards on rope joints and a dinghy floats free, all on `buoyancy`
sections; the sailor is a character with a `swimmer` section.

A second in, the harbour master calls in the `storm` preset (the sample carries its own presets
in `harbour_assets/content/weather`, so a package finds them). Its gale is over twice the wind
the sea was made for, so the waves swell to four times their height while the sailor swims out
and pushes the dinghy. The report records the sea at the breakwater's mouth and the highest it
has been, the strokes swum and where the dinghy ended up.

Components: `Sailor`, `Harbourmaster`, `HarbourCamera`.

## Cornell box

```bash
target/debug/ackee run samples/gi_rust
```

A room with a red wall on the left and a green one on the right — the standard picture of
indirect light, because the colour those two bleed over everything is impossible to miss when
it is wrong. Nothing here is baked: the engine turns the room into voxels every frame, traces
probes through them, and the bounce follows whatever the light does.

Press **E**. The door in the back wall swings open, daylight falls through it onto the floor,
and a moment later the walls are painting the ceiling and the blocks. Press it again and the
room is back to its lamp. The sun swings across the sky throughout, so the shaft of daylight
moves and everything indirect moves with it.

The floor is faintly polished, so it shows what stands on it — screen-space reflections, with a
reflection probe in the middle of the room behind them for the parts of the room the screen
cannot show.

The scene turns it on with two lines:

```ron
environment: (dynamic_gi: true, reflections: true),
```

The gameplay is only the door, the sun and the display: `Door` swings the hinge, `SunCycle`
turns the light from the elapsed time (so a replay puts the sun in the same place every run),
and `GiHud` prints what is on. The light is the engine's.

`replays/tour.ron` opens the door at frame 90 and shuts it at 480, which is what `ackee parity`
and the tests replay. The room is also covered by a light probe volume: bake it — from the CLI,
or with **Bake from Dynamic GI** in the editor, which fills it from the probes in a millisecond
— and WebGL2-class GPUs, which have none of this, see the same light.

## Showroom

```bash
target/debug/ackee run samples/showroom_rust
```

A polished hall with a mirror panel on each side facing the other, a chrome sphere on a plinth
between them, glowing blocks against the walls, the demo robot walking past and puddles that
fill and drain. The camera circles it; there is nothing to press.

Everything in it is something the screen cannot reflect. The mirror shows what is behind the
camera. The sphere shows the whole hall at once, including the blocks off the sides of the
frame. The robot's reflection is the pose it is in, not the pose its mesh was uploaded in. And
because the mirrors face each other, the one in front of you shows the one behind you and, in
that, the room — one bounce deep, which is what a reflection pass affords.

The scene asks for it in one line:

```ron
environment: (reflections: (mode: Auto, resolution: Half, distance: 60.0, max_roughness: 0.45)),
```

`Auto` traces the scene on a GPU with ray queries and marches the screen on one without, so the
same sample runs either way — run it with `ACKEE_RAY_TRACING=off` to see the difference, which
is the quickest demonstration of what the hardware buys. The editor's **Traced reflections** and
**Reflection ray distance** views show the rays on their own.

The gameplay is only movement: `Orbit` circles the camera, `Patrol` walks the robot, `Puddles`
spreads and shrinks the water and `ShowroomHud` prints what is on. The reflections follow by
themselves.

`replays/tour.ron` is empty — the sample drives itself from the elapsed time — and says how long
a run is for `ackee parity` and the tests.

## Warehouse

```bash
target/debug/ackee run samples/warehouse_rust
```

A distribution warehouse: 1,000 racks in long aisles carrying 20,000 crates, drums and pipe
bundles, three conveyors moving crates along the middle aisle, a forklift running its round and
a camera flying down the aisle and around the ends. There is nothing to press.

The point of it is what you cannot see. Standing in the aisle, nearly every one of those 20,000
props is inside the camera's frustum and nearly none of them is visible: the racking on both
sides hides almost everything, and the half of each crate facing away hides itself. The CPU
frustum test that serves every other sample has almost nothing to say here, and the GPU's
per-meshlet test culls about 95% of the scene — a little under half of that by the depth
pyramid, which is the part that knows about the racking.

None of it is asked for in the scene. A static `MeshRenderer` takes the meshlet path wherever
the GPU supports it; see [GPU-driven rendering](gpu-driven.md) for what that means and what it
costs. To watch the difference, run it three ways:

```bash
target/debug/ackee run samples/warehouse_rust                          # mesh shaders
ACKEE_MESH_SHADERS=off target/debug/ackee run samples/warehouse_rust   # indirect draws
ACKEE_GPU_DRIVEN=off target/debug/ackee run samples/warehouse_rust     # CPU culling, as before
```

All three render the same picture. The editor's **Meshlets** view colours each cluster and
**Occlusion** shows only what the pyramid dropped.

The props themselves are generated: `cargo run -p ackee_engine --example make_warehouse_assets`
writes 96 crate, drum and pipe-bundle models, the racking and the forklift from a seeded
generator, the way the island's assets are made. They are deliberately flat-shaded — four
vertices a face, shared with nothing — which is the awkward case for meshlets and is covered in
the rendering chapter.

The gameplay is small: `Warehouse` spawns the racks and props at begin-play from an integer hash
of the slot, so the same crate is always in the same place; `Conveyor` carries crates and loops
them; `Forklift` drives its round; `FlyThrough` moves the camera along a four-leg path; and
`WarehouseHud` prints the count and where the camera is.

`replays/flythrough.ron` is empty — the sample drives itself from the elapsed time — and says
how long a run is for `ackee parity` and the measurements in `docs/perf.md`.

## Gallery

```bash
target/debug/ackee run samples/gallery_rust
```

A hall with two rows of plinths, a statue on each, a curator walking a lap of it and a spot light
sweeping from one end to the other. There is nothing to press.

It is a gallery because a gallery is the one scene where the warehouse's answer is no use. There,
culling decides whether a crate is drawn at all, and a crate is forty triangles either way. Here
nothing is hidden — the hall is open and every statue is in frame — and the only question worth
asking is *how much* of each statue this frame needs. The curator walks rather than flies, so the
distances are the ones a person stands at: a metre from the statue going past and thirty from the
one at the far end, at the same moment, out of the same asset.

The first run pauses for about three seconds: the cluster DAGs are built at cook time, and a
loose run has no pack to read them from, so it builds them itself. `ackee cook samples/gallery_rust`
does it once instead. See [Virtual geometry](virtual-geometry.md) for what it is doing, and the
**Clusters**, **ClusterLevel** and **Pages** debug views for seeing it.

The statues are generated: `cargo run --release -p ackee_engine --example make_gallery_assets`
writes five noise-displaced spheres and three fractal pedestals from a seeded generator, with a
`virtual: true` settings file beside each statue and none beside the pedestals — a few hundred
triangles has nothing to stream. Pass a ring count to make them bigger; the builder is linear, so
two million triangles a statue is about sixteen seconds of cooking each.

The gameplay is small: `Gallery` places a pedestal and a statue at every plinth at begin-play
from an integer hash of the slot, `Turntable` turns each statue so the cut keeps changing with
the camera still, `Spotlight` sweeps the hall so the shadow cascades pick a cut of their own
every frame, `Curator` walks the lap, and `GalleryHud` prints the count and where the camera is.

## Character studio

```bash
target/debug/ackee run samples/character_rust
```

![The character studio](images/character_studio.png)

A single figure on a studio floor, turning slowly in front of the camera. A/D or the arrow keys
turn the turntable by hand, W/S dolly in and out, F swaps between the whole figure and a
head-and-shoulders portrait, and 1, 2 and 3 switch between the idle, the greeting and the walk.
The walk carries the character around a 1.15 m circle at exactly the 1.10 m/s its cycle was
built for, so its feet stay planted; stopping walks it back to the middle of the studio.

Half a second in, `Reach` (Phase 65) has the figure reach its right hand out in front of it and
back again with [full-body IK](full-body-ik.md): `set_effector` on the right hand and
`pin_effector` on both feet, at a weight that eases in and out. The scene gives the figure no
rig, so the first effector attaches one from its skeleton's humanoid roles. How far the hand
ended from the point goes into the report as `reach_miss`.

Everything the sample renders is generated, with no scanned or downloaded assets:

```bash
cargo run --release -p ackee_engine --example make_character_assets
```

writes `samples/character_assets` in about two seconds. The figure is built as ring grids — the
torso and limbs are swept tubes, the head is an ellipsoid sculpted with a few dozen soft bumps
and hollows into a skull, a face and ears — and comes out as 40,000 vertices weighted to a
21-bone skeleton, with an idle that breathes and blinks, a walk cycle and a greeting. The maps
are then baked by rasterizing that mesh into the atlas once and painting each texel from the
world position and normal behind it: skin tone by body region, the features of the face by
where they sit on the head, the weave of the shirt and the twill of the trousers, hair strands
cut out by the alpha at the hairline, and an occlusion map traced from every vertex through a
voxel grid of the figure. `sky/studio.hdr` is the room itself: a key box high on one side, a
wider and dimmer fill on the other, a rim light behind and a grey cyclorama.

The scene lights it the way a photographer would. The same three sources appear twice over: in
the environment image, which provides the ambient light and the reflections, and as spot lights
that cast the shadows. Skin, cotton, denim, leather, hair and the cornea are all one material —
the roughness map is what tells them apart, from 0.14 on the eye to 0.84 on the trousers — and
the base colour's alpha cuts the hairline out, so the material is `Masked`.

Components: `StudioCamera`, `CharacterStage`.
Assets: `samples/character_assets`.

## Villa

```bash
target/debug/ackee run samples/villa_rust
```

![The villa](images/villa.png)

Andrea Palladio's Villa Almerico Capra, "La Rotonda", as he printed it in *I quattro libri* (1570) and as Scamozzi finished its dome: a square block on a podium, a six-columned Ionic portico on each face reached by a full-width flight of steps, and a round hall thirty Vicentine feet across rising through the house to a frescoed dome with an oculus. Every model was made in Blender by the scripts in `tools/blender_art/villa` and brought in through `ackee import` (Phase 71); [`samples/villa_assets/reference/README.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/samples/villa_assets/reference/README.md) says what it follows and where from.

Nothing to press. The villa drives itself — the camera pulls focus from the table at the foot of the south steps to the portico, then climbs the steps on a curve, passes between the middle columns and goes in through the door; a visitor walks ahead of it into the hall; the armillary sphere on the table turns — and all of it is a function of the elapsed time, so every run is the same run. It is a sample to look at rather than to play, which is the point: everything in the frame is the renderer doing its work, and none of it is scripted.

What to look for, roughly in the order Phase 19 built it:

- **The sky is computed.** There is no HDR image anywhere in the sample. `sky_atmosphere` puts the sun four degrees above the horizon in the east, and the orange light, the reddening of the sun itself, the haze over the terrace and the blue in the shadows all come out of the same tables. Raise the sun in the editor and every one of them follows.
- **The shafts are worked out, not placed.** The south portico stands across the low sun and the terrace is in fog, so the light reaches the air between the columns and the shafts are wherever the columns are not.
- **The shadows are soft at the far end.** A sun this low throws the columns' shadows the length of the portico and the steps, and the penumbra widens with the distance to what casts it. The contact march keeps the table's feet and the props on it from floating.
- **One prop per material extension:** a red lacquered cabinet under a clear coat in the passage, a chrome armillary sphere, a green glass decanter that tints the table under it, a velvet settee that lights up at its grazing edges, wax candles on a brass candelabrum that light goes into and comes out of, and an iridescent bowl.
- **Indoors is two stops down.** A rect light in the oculus and an IES downlight just inside the door light the passage and the hall, and a render volume from the door inward drops the exposure and thins the fog. Watch the camera go through the doorway: nothing switches, because the volume blends over the metre and a half either side of the threshold.
- **The focus pull.** The camera is physical — a 28 mm lens at f/2 on a full frame — and `Photographer` calls `set_camera_focus` every tick with a number that moves.
- **Levels of detail, made by the import.** The thirty-two Ionic columns, the twenty statues in three poses and the props have two generated levels each, and the visitor, baked in the character creator, has the two the bake makes.

Nothing was downloaded and nothing is a photograph: the textures are painted by a Python script, the frescoes are painted for the sample rather than copied, and [`samples/villa_assets/LICENSES.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/samples/villa_assets/LICENSES.md) says where every file came from. `tools/blender_art/villa/README.md` makes all of it again.

It is also the sample to render offline, since it is a shot rather than a game:

```bash
target/debug/ackee render samples/villa_rust --out frames/ \
    --replay samples/villa_assets/replays/tour.ron --frames 240 --samples 16
```

Components: `Photographer`, `FanSpin`, `Stroll`.
Assets: `samples/villa_assets`.

## Portrait

```bash
target/debug/ackee run samples/portrait_rust
```

![The portrait](images/portrait.png)

> **Work in progress.** Everything the sample exercises runs, is deterministic and is compared
> between the C++ and Rust builds, but Ada does not yet look the way the phase wants her to. What
> is known to be wrong is written down in [docs/perf.md](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)
> under "The portrait at 1080p": the skirt lets her thighs through when she walks, the hairline
> is ragged, the face is soft because MakeHuman's CC0 skins paint the whole body into one 2048
> atlas and the face gets a few hundred pixels of it, and the expression wrinkle maps are not
> written. The pictures on this page are of that state.

Ada stands on the flagstones in front of a paper backdrop, lit by a photographer's key at
forty-five degrees with a fill, a rim and a wash on the paper behind her, and says hello. Space
plays her performance again, X stops it, W changes the dress, S sends her for a walk up the lawn
behind her (and out of the light, which is what walking off a set looks like), F switches the fan
off and on again, and K knocks her over.

She is the only character in the repository nobody drew. Her body, her face, her skin, her eyes,
her hair and her dress come out of `crates/ackee_character` and its content pack -- a processed
subset of MakeHuman's CC0 asset library, see [The character creator](character-creator.md) --
from a few hundred bytes of recipe (`Ada.creator.ron`), baked into a glTF and committed:

```bash
cargo run --release -p ackee_engine --example make_portrait_assets
```

writes the whole of `samples/portrait_assets` -- 16.67 MiB of it -- the same bytes every time.

Six of the seven components are each one thing the phase added, and each leaves a number in the
report; the seventh, `PortraitCamera`, swings the lens through a thirty-degree arc in front of
her and follows her up the lawn:

- **`Performance`** plays `hello.facecap.ron` through `play_face_performance`. The clip is
  synthesised rather than captured: a viseme sequence for the mouth with blinks, brows and a
  smile written over it. It carries no head rotation on purpose, because the look-at owns the
  head.
- **`LookAt`** calls `look_at` on the `head`, `left_eye` and `right_eye` chains every fixed tick
  with the camera's position, at a weight that eases in and out. The chains share the turn and
  each stops at its own limit, which is the difference between a look and a head on backwards.
- **`Wardrobe`** cycles `set_character_variant`. A bake wears the outfits its recipe named and
  cannot take one off again, so what changes here is a `KHR_materials_variants` variant the
  generator adds over the dress.
- **`Stroll`** drives the graph's `speed` parameter into a blend space, walks her off the
  flagstones with `set_foot_placement(true)` on, and counts the walk clip's own `Footstep`
  notifies through `animation_event_fired`. The lawn is one generated heightfield tile with a
  cross-fall and a ripple on it: wherever the cycle plants a foot, the sole is within two
  centimetres of the ground, all the way up.
- **`Knockdown`** hands her to the ragdoll, waits, calls `ragdoll_get_up`, and sets the graph's
  `getting_up` for one step, which is what sends the state machine into `GetUp`. The transition
  back out of it is automatic when the clip ends.
- **`FanSpin`** turns the pedestal fan and blows the wind it stands for: while it is running it
  calls `set_wind` with the direction the fan faces at a couple of metres a second, and F eases
  the wind back to still air. That direction comes out of a sine and a cosine rather than a
  quaternion turning a vector -- the two SDKs disagree on that arithmetic by a bit, and this
  number reaches the cloth solver, whose hash is in the report.

The scene asks for `hair: Cpu` and `cloth: Cpu`, which is what makes the sample comparable at
all. The strands and the skirt are stepped by `ackee_anim`'s XPBD on the fixed tick instead of
by the renderer's compute simulation, which costs a few hundred microseconds and buys hashes the
report can carry -- so two runs of the portrait can be held to the same hair and the same skirt,
and the C++ half to the Rust one. The wind that moves both is the fan's.

The skirt fits inside the CPU path's budget because the creator gives a garment's simulated
region a primitive of its own: the dress bakes as a bodice that only follows the skin and a
skirt that hangs, and what is measured against `MAX_DOWNLEVEL_CLOTH_VERTICES` is the skirt
alone. `crates/ackee_engine/tests/portrait.rs` holds the engine to all of it, and her whole
ragdoll -- shins and feet included -- is on her while she walks, because a foot-placement ray
excludes every body of the character that cast it.

Nothing in it was scanned or bought: no Mixamo clip, no captured face, no HDRI and no stock
texture. Ada is baked from the creator's pack, which is MakeHuman's asset library -- released as
CC0 in 2020 -- processed by this repository's own code; everything else here is written by that
code and nothing else.
[`samples/portrait_assets/LICENSES.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/samples/portrait_assets/LICENSES.md)
says where each file came from, file by file.

Components: `PortraitCamera`, `Performance`, `LookAt`, `Wardrobe`, `Knockdown`, `Stroll`,
`FanSpin`.
Assets: `samples/portrait_assets`.

## Seasons

```bash
target/debug/ackee run samples/seasons_rust
```

![The seasons island](images/seasons.png)

Nothing to press. The island drives itself: the clock runs at sixty times, so one game day takes
twenty-four seconds and a thirty-second run is a sunrise, a noon, a sunset, a night and the next
morning. Over the same run `Forecast` walks the weather through five states -- clear at the start,
rain at two seconds, a storm at six, clearing at sixteen and snow at twenty-one -- and everything
in the frame follows from that one state.

What to look for, roughly in the order the phase built it:

- **One state drives all of it.** `Forecast` calls `set_weather_preset` five times and nothing
  else. The sky, the sun's colour and height, the fog, the exposure, the wind in the reeds and in
  Isla's hair, the rain and then the snow in the air, the wet and then the white on the ground,
  the strike rate and the volume of the three ambience beds are all read from the weather rather
  than set beside it.
- **The sun and the moon are turned by the clock.** Neither light has an orientation of its own
  after the first tick: the `sun` and `moon` flags hand them to the weather, which puts them where
  the hour, the latitude (18° N) and the date (the June solstice) say. Watch the shadows swing the
  length of the pier between noon and five.
- **The indirect light is keyframed.** A baked probe volume is right for one hour and wrong for
  every other, so the volume over the hut is baked at midnight, six, noon and six again
  (`light_probes.times`) and the runtime blends the two nearest as the clock runs.
- **The lee behind the hut.** A `wind_zone` that *replaces* rather than adds, with two metres of
  falloff, sits off the hut's downwind corner. Isla's skirt and the bob stream in the storm and
  drop while she crosses it -- and because both are simulated on the CPU (`hair: Cpu`,
  `cloth: Cpu`) that is a number in the report rather than a claim in this paragraph.
- **The footsteps know what is under them.** `Walker` turns each `Footstep` notify from the
  animation graph into a sound chosen by `terrain_layer_at`: sand on the beach, grass above it,
  planks on the pier (which the terrain knows nothing about, so the walk tests the deck's
  rectangle), and snow over all of it once the cover is deep enough.
- **The ambience is three beds, not one.** `DayCycle` starts `sounds/wind_bed.wav`,
  `sounds/rain_bed.wav` and `sounds/snow_bed.wav` silent and drives each of them from the weather:
  the wind against eighteen metres a second, and the rain and the snow each from
  `precipitation_intensity` when what is falling is theirs. So the shower, the storm and the
  blizzard are three sounds rather than one sound louder, and the last five seconds are audible
  and not only drawn. The volumes are quantized to sixteenths, which is what keeps the game
  report a page rather than a line a tick.
- **The bolts are seeded.** Two runs with the same scene seed strike at the same ticks and the
  same places, the thunder arrives by distance at 343 m/s, and `Lightning` polls
  `weather_events()` and makes Isla flinch at anything inside three hundred metres.

Everything in it is generated: the island, the hut, the pier, the banner, the plants, the ground
textures, Isla herself, her graph and every wav. There is nothing to download.
[`samples/seasons_assets/LICENSES.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/samples/seasons_assets/LICENSES.md)
says where every file came from, which is: here, except for the CC0 MakeHuman library that Isla is
baked out of.

At 1920×1080 on an RTX 4070 the settled storm — the deck closed over the sun, the rain at 0.9 and
twenty-two metres a second of wind — runs at a mean of **9.6 ms** a frame, of which the weather's
own passes are at most 1.0 ms; the breakdown and the other two moments of the day are in
[docs/perf.md](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md).

Two things the sample does not do yet, written down rather than hidden:

- The snow underfoot is the **weather's** `snow_cover`, not the surface grid's. The grid is the
  authoritative per-cell state and ABI 1.15 has no call for it, so a walk through the hut's
  doorway in a blizzard would still crunch. Nothing in this sample walks indoors.
- No material here sets `weather: false` or a `porosity` of its own. The flag and the dial both
  exist, but nothing in this scene is indoors and nothing in it is glass or polished stone, so
  every surface takes the default: the weather touches it, and it darkens by half when it is wet.

Components: `DayCycle`, `Forecast`, `Walker`, `Lightning`, `SeasonsHud`.
Assets: `samples/seasons_assets`.


Since Phase 53 the island's weather varies over it: a weather volume makes everything thirty
metres up and more three degrees below freezing, so the hilltop snows (precipitation `Auto`)
while the shore rains from the same clouds, and a squall line born out to sea in the west drifts
over the island on the wind, raining, gusting and striking hardest at its heart.
## Import gallery

```bash
target/debug/ackee run samples/import_gallery_rust
```

![The import gallery](images/import_gallery.png)

Nothing to press. Three plinths stand in a dark room under a spot each, the camera sweeps slowly
round them and back, the gold knot and the glazed vase turn, and a stone ball dropped on the
right-hand plinth lands and stays there. It is a sample about the door rather than the room:
everything on the plinths, the plinths themselves and the floor came in from a file some other
tool would have written, through `ackee import`.

`samples/import_gallery_assets` keeps both halves. `source/` holds what came from outside, and
`models/` and `textures/` what the import pipeline wrote from it; the scene names only the second,
and the cook leaves the model sources out of the pack because each model's settings file names
the file it was made from.

- **An FBX in centimetres with Z up.** `source/plinth.fbx` is written the way 3ds Max and
  Blender write one, with 3ds Max's physical materials. It arrives a metre and six high and
  standing up because ufbx converted both, and it names two things by Unreal's conventions:
  `Plinth_LOD1`, a coarser level without the mouldings, which the plinths further from the camera
  are drawn with; and `UCX_Plinth_00`, a convex hull, which became `models/plinth_UCX0.glb` and a
  `colliders` entry in `models/plinth.glb.model.ron`. The level gives each plinth that collider as
  a child, the way the editor places an imported model, and the ball landing on it at 1.26 m is
  what shows the hull is the plinth's shape and in the plinth's place. The import merges the
  plinth's blocks by material (`--merge`), which is also what bakes the file's turn from Z up into
  the vertices.
- **An OBJ with an MTL.** `source/knot.obj` is positions and faces and nothing else, as exporters
  often leave it; the importer makes smooth normals with a crease angle. Its MTL uses the PBR
  extension, `Pm 1.0` and `Pr 0.24`, so the gold arrives as a metal rather than as Phong's nearest
  guess. It named no levels of detail, so the import made two with the simplifier
  (`import.lods: (count: 2, ratio: 0.5)`).
- **A compressed glTF.** `source/vase.glb` needs `EXT_meshopt_compression` and
  `KHR_mesh_quantization`, as gltf-transform's `meshopt` command leaves a file. The engine's loader
  refuses it and says to run `ackee import`; the import decodes it into the plain
  `models/vase.glb`.
- **A texture set.** `source/tiles/` holds five maps in Poly Haven's naming (`_diff`, `_nor_dx`,
  `_rough`, `_ao`, `_disp`), which `ackee_import::texture_set` made into
  `textures/gallery_tiles.material.ron`: roughness and occlusion packed into one
  `_orm` texture, the height map walked by parallax on the Full tier, and the DirectX normal map
  copied as it is with a `.texture.ron` side-car that sets `flip_green`, rather than rewritten.

Every file here was generated for the repository and is CC0; nothing was downloaded:

```bash
cargo run --release -p ackee_import --example make_import_gallery_assets
```

writes the sources and then imports them, the way a developer would with `ackee import --into`.
[`samples/import_gallery_assets/LICENSES.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/samples/import_gallery_assets/LICENSES.md)
lists every file, and `ackee import` on any of the models reports it as credited there.
`cargo test -p ackee_import --test import_gallery` imports the committed sources again and
requires every committed model, level, hull, texture and settings file to come out byte for
byte, so what is committed is what the pipeline makes.

Components: `Orbit`, `Turntable`.
Assets: `samples/import_gallery_assets`.

## Fire and smoke

```bash
target/debug/ackee run samples/fire_smoke_rust
```

Nothing to press. A camp fire burns at dusk between three stones. It is one entity naming one
effect, `effects/fire.fx.ron`, of three emitters built from module stacks (Phase 76):

- **flames**, rising additive billboards whose size follows a smooth curve and whose colour runs
  through a gradient; a `Light` module makes six of them point lights through the clustered
  lights, so the stones flicker with the fire;
- **smoke**, lit puffs that `modules/drift.graph.ron`, a CPU module, swirls each fixed step
  through the graph VM: where the smoke goes is the same in Rust and C++ and is hashed in the
  report;
- **embers**, sparks streaked by their velocity, with `modules/embers.matgraph.ron`, a GPU
  module the material compiler turns into a kernel when the effect loads (the effects debugger
  shows its size; drawing GPU modules in the renderer's particle pass is still to come).

A `Stoker` throws 24 embers at the start of every second. The report carries the particle hashes
of `Fire`, `Fire/smoke` and `Fire/embers`; `samples/parity.toml` runs it in both languages.

## Swarm

```bash
target/debug/ackee run samples/swarm_rust
```

**WASD** flies the player over the field and **Space** widens its repeller. Four hives hatch
900 agents each, a few a frame, and the agents flock: they keep together, line up with their
neighbours, keep apart and wander, and they scatter from the player. An agent that gets within
half the repeller's radius is caught and despawned.

None of the agents is a behaviour. Each is an entity with `Transform` and `Boid`, a data
component, and six systems run the swarm:

- `hatch` spawns agents through commands;
- `bin` sums the swarm into a grid held in the `Grid` resource;
- `steer` and `fly` turn and move every agent, in pieces of 1,024 across the workers;
- `catch` despawns what the player reaches;
- `draw`, a main-thread system, draws each agent as a streak.

The flocking weights are the `Flock` resource, which the scene sets in its `resources` map and
the Systems panel edits. The player's `Pilot` is a behaviour on an entity that also has a
`Repeller` data component, which it writes and the systems read.

`samples/parity.toml` runs it in both languages, dynamic and packaged, with
`replays/flight.ron`, at the default thread count and at `ACKEE_THREADS=1`, and compares the
reports byte for byte. The report's globals are the swarm's counts: 3,600 hatched, 38 caught
and 3,562 alive after 600 frames. The Rust module also has the same flocking written as
behaviours (`BoidBehaviour` and `Flockmaster`) for `swarm_bench`, which times both
([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#data-and-systems-against-behaviours-phase-26)).

## Breachline

```bash
target/debug/ackee run samples/breachline_rust
```

![Breachline](images/breachline.png)

A first-person shooter, and the one sample that is a game from its title screen to its end
screen rather than a demonstration of one thing. You board the freighter *Halcyon Drift* at its
docking ring and fight the ship's machines sector by sector - cargo bay, spine, crew deck - to
the reactor, where the Warden that runs them lives. Clearing a sector unlocks the console by its
door; opening the door checkpoints the game.

WASD and the mouse, Space to jump, Shift to sprint, Mouse 1 (or Left Ctrl) to fire, R to
reload, E for door consoles, F for the flashlight, 1 2 3 and Q for weapons, Esc to pause. All of
them but Esc are the player's to change.

What it is for is everything round the shooting:

- **It starts at a main menu**: Continue, New Game, Load Game, Options, Quit to Desktop, with
  the ship turning slowly behind it. `Continue` loads whichever slot was saved last, which it
  finds by reading a stamp out of each with `save_peek`.
- **The pause menu** has Continue, Save Game, Load Game, Options, Return to Main Menu and Close
  to Desktop. Three slots and the checkpoint; each row says where that save is, how long in,
  and the score, read out of the file without loading it.
- **Every widget takes the mouse and the keyboard.** `ui.rs` is a small immediate-mode layer
  over `ui_rect` and `ui_text` - buttons, cyclers, sliders you can drag - in which moving the
  mouse over a widget and arrowing to it are the same thing, so the two never disagree.
- **Key bindings**: two per action, keys or mouse buttons. Click a cell and press something; a
  key already in use moves to the new action. The HUD's prompts name whatever is bound.
- **Nothing changes until Apply.** The options screens edit a copy; Apply puts it in force in
  the frame it is pressed - from the pause menu the ship behind the menu changes as you watch -
  and Back without Apply throws the copy away.
- **Graphics options**: quality presets and the settings under them through `set_graphics` -
  reflections off, screen-space or ray traced, and at half or full detail - with anything the
  GPU refuses shown as refused; the window's size through `set_resolution`;
  and a **render resolution** - 540p to 2160p, or native - which sets `render_scale` to that
  height over the window's. The scene is rendered at that size and scaled up, and the menus and
  HUD stay at the window's, so dropping the render resolution never blurs the text.
- **Upscalers**: the **Anti-aliasing / upscaler** row offers the engine's own 0 to 4 (none,
  FXAA, TAA, FSR, DLSS), so a saved setting or a recorded replay means the same thing to the
  game and the engine. With FSR or DLSS chosen, the render resolution row becomes the quality
  mode, and sharpness, Ray Reconstruction and frame generation appear where this machine can
  run them, asked through the `upscaler_available_*` and `frame_generation_available` names.
  In the windowed player a **Dynamic resolution** row beside frame generation holds 60, 90 or
  120 frames a second (a GPU budget of 16.6, 11.1 or 8.3 ms) by moving the render resolution,
  or is off; until the player chooses, it shows what the project's `[window]` setting asked for.
  See [Upscaling and frame generation](upscaling.md).
- **Options outlive saves.** They are the engine's player settings (`ctx.setting`), kept
  beside the saves and not in them, and go back on top of whatever rendering settings a
  loaded save brings with its scene.
- **New Game and Return to Main Menu reload the scene** (`ctx.reload_scene`) rather than put
  the ship back by hand. A global the scene does not name, `boot`, is carried across the
  reload and tells the component that wakes up in the fresh scene which of the two it was.
- **Its replays use the mouse.** `replays/mouse.ron` clicks through Options, the graphics tab,
  the render resolution and Apply, then New Game, turns and fires with the mouse, pauses, and
  clicks Close to Desktop - which ends the run.

The whole game is one component, `Game`, on the player. Everything that moves - 21 machines,
40 bolts, tracers, explosions - is in the scene from the start and parked below the deck, so
nothing is spawned while playing and a save is just where things are plus a few dozen globals.
`scripts/make_breachline_level.py` writes the scene and the code's layout tables from one
description, so they cannot disagree; `scripts/make_breachline_sounds.py` synthesizes every
sound.

It is a work in progress. It is in Rust only so far, so it is not yet in
`samples/parity.toml`; the sectors past the cargo bay and the Warden fight have been built but
not played through; and the level is primitives with materials on them, with no art pass.

Components: `Game`.
Assets: `samples/breachline_assets`.

## Fogbound

Fogbound has its own repository, [OppositeMusical/Fogbound](https://github.com/OppositeMusical/Fogbound). It moved there on
2026-10-01, with its history: the game module (`samples/fogbound_rust`), its assets
(`samples/fogbound_assets`, with `DESIGN.md`), the Blender scripts that make them
(`tools/blender_art/fogbound`) and its integration tests. It depends on the engine through Cargo
git dependencies pinned to one commit; its README covers building `ackee` and the player from
that commit to run it.

![Fogbound](images/fogbound.png)

A first-person wave-survival game, and the sample for the look the engine's [toon shading and
ink outlines](rendering.md) give. The fog has come down over Hollow Pines, a mill town on the
north-west coast in late autumn, and the Hollow come out of it: creatures of bark, moss and
lantern-light. Hold out wave after wave, earn scrap, buy guns off walls, drink tonics for perks,
spend sparks on an upgrade tree at the workbench, and watch the weather turn.

Much of the engine came from what it needed: the toon shading and ink outlines, first-person
view-model materials, `load_scene`, navigation meshes, gamepads, bus reverb, spot-light shafts,
the visibility switch, rooms and portals, the appearance override, scalability settings and
whole-model levels of detail. The ADRs and `docs/perf.md` still cite its maps and source
files by the paths they had here, which are the same paths in its repository.

## Watching a recorded run

Both games include input recordings:

```bash
target/debug/ackee run samples/blaster_rust --replay samples/blaster_assets/replays/play.ron
```

Record your own with `--record my_run.ron`. Recordings are frame-indexed and replay at a fixed
60 Hz step, so a replay plays out the same way every time.

## Checking that C++ and Rust agree

Every sample exists in both languages and must behave identically. `samples/parity.toml` lists
them:

```toml
[[sample]]
name = "blaster"                            # samples/blaster_cpp and samples/blaster_rust
frames = 600                                # frames before the screenshot and report
replay = "blaster_assets/replays/play.ron"  # recorded input
simulate_frames = 900                       # headless simulation in the engine's tests
package = true                              # also compare packaged builds
static = true                               # and builds with the module linked in
```

```bash
target/debug/ackee parity          # every sample; or name some: ackee parity demo
```

runs each sample in the player for both languages with the same input and requires
byte-identical screenshots and reports. With `package = true` it also packages both and
compares the packaged runs with the dynamic ones. `cargo test -p ackee_engine --test parity`
simulates the samples that have a replay without a GPU. To add a sample, create
`samples/<name>_cpp` and `samples/<name>_rust` and add it to the table; both checks pick it up.

A row can also run another row's projects with graphics settings of its own. `sample` names
the projects, and `graphics` holds settings by name — the ones gameplay sets with
`set_graphics` — that every run of the row has from its first frame:

```toml
[[sample]]
name = "villa_fsr"                          # what `ackee parity villa_fsr` selects
sample = "villa"                            # runs samples/villa_cpp and samples/villa_rust
frames = 420
replay = "villa_assets/replays/tour.ron"
package = true
graphics = { anti_aliasing = 3, upscaler_quality = 1 }   # FSR at Quality
```

The settings reach the player through the `ACKEE_GRAPHICS` environment variable
(`anti_aliasing=3,upscaler_quality=1`) and are laid over the scene on its first frame, so the
C++ and Rust builds, loose and packaged, all draw with them. A name the engine does not know, or
a value outside its range, is refused when the table is read. `villa_fsr` and `seasons_fsr` are
the rows that hold the portable FSR to the same byte-for-byte standard as everything else; see
[What parity covers](upscaling.md#what-parity-covers).

## Graph interop

```bash
target/debug/ackee run samples/graph_interop_rust
```

Press Enter to try a code on the vault's keypad. The first two tries are wrong; the third
turns the keypad light green and the door slides up into the wall.

The door is a graph, `samples/graph_interop_assets/graphs/Door.graph.ron`, in the graph
module `vault` that both projects list under `[[graphs]]`. It sits on the keypad entity
beside the native `Keypad` component and uses it the way C++ and Rust components use each
other: it calls `check_code`, handles `code_accepted` and `code_rejected`, and exposes a
`Progress` function that the keypad calls every frame. `Easing.graph.ron` is a function
library the door uses for its motion.

Components: `Keypad` (native) and `Door` (graph).
Assets: `samples/graph_interop_assets`. The graphs ship as loose files beside the pack in a
packaged build.
