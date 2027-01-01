# The gameplay API

Both SDKs expose the same engine functions. In Rust they are methods of `Context` (the `ctx`
argument of every callback). In C++ they are member functions of `ackee::Component`. Functions
that take an entity work on any entity; the ones without one work on the component's own entity.

Functions that can fail return `bool` (Rust and C++) or an `Option` / `std::optional`: `false`
or empty means the entity is gone or lacks the needed component.

## Entities and transforms

| Rust | C++ | |
|---|---|---|
| `ctx.entity()` | `entity()` | This component's entity |
| `ctx.transform()` / `ctx.set_transform(&t)` | `get_transform()` / `set_transform(t)` | Own transform, in world space |
| `ctx.transform_mut().rotate_y(a)` | `transform().rotate_y(a)` | Edit own transform in place |
| `ctx.transform_of(e)` / `ctx.set_transform_of(e, &t)` | `get_transform(e)` / `set_transform(e, t)` | Another entity's |
| `ctx.find_entity("Name")` | `find_entity("Name")` | First entity with that name |
| `ctx.entity_name(e)` | `entity_name(e)` | |
| `ctx.spawn()` / `ctx.despawn(e)` / `ctx.is_alive(e)` | `spawn()` / `despawn(e)` / `is_alive(e)` | |
| `ctx.spawn_prefab(path, &t)` | `spawn_prefab(path, t)` | Instantiate a prefab file |
| `ctx.spawn_prefab_with(path, &t, &[("Bolt", "dir_x", Value::F32(0.5))])` | `spawn_prefab_with(path, t, {{"Bolt", "dir_x", 0.5f}})` | Instantiate a prefab with its gameplay components' fields set before any begins to play; the null entity, and nothing spawned, for a type or field the host does not know or a value of the wrong type (ABI 1.51; the graph node **Spawn Prefab With**) |
| `ctx.local_transform()` / `ctx.set_local_transform(&t)` | `get_local_transform()` / `set_local_transform(t)` | Relative to the parent (also `_of(e)` / `(e, t)` forms) |
| `ctx.parent_of(e)` / `ctx.children_of(e)` | `parent_of(e)` / `children_of(e)` | The hierarchy |
| `ctx.set_parent(e, Some(p), keep_world)` | `set_parent(e, p, keep_world)` | Parent (or detach with `None` / `std::nullopt`) |
| `ctx.fixed_tick()` / `ctx.fixed_step()` | `fixed_tick()` / `fixed_step()` | Fixed simulation steps so far, and their length |

A child's transform follows its parent. `transform` and `set_transform` always work in world
space, so code that doesn't use parenting needs no changes; use the local versions to move a
child relative to its parent. Despawning an entity despawns its children too.

`Transform` has `translation`, `rotation` (a quaternion) and `scale`, plus helpers:
`from_xyz`, `looking_at`, `looking_to`, `rotate_x/y/z` and `forward`.

## Other components

| Rust | C++ | |
|---|---|---|
| `ctx.call_function(e, "Door", "open", &[Value::F32(2.0)])` | `call_function(e, "Door", "open", 2.0f)` | Call a function of a component, in either language |
| `ctx.field(e, "Door", "owner")` / `ctx.set_field(e, "Door", "gold", v)` | `get_field(e, "Door", "owner")` / `set_field(e, "Door", "gold", v)` | Read or write a property |
| `ctx.emit_event("opened", &[...])` | `emit_event("opened", ...)` | Emit an event this component declares |

See [Properties, functions and events](reflection.md).

## Rendering

| Rust | C++ | |
|---|---|---|
| `ctx.set_camera_focus(e, metres)` | `set_camera_focus(e, metres)` | Where the lens is focused. `false` without a [physical camera](rendering.md#a-physical-camera) |
| `ctx.set_camera_exposure_compensation(e, stops)` | `set_camera_exposure_compensation(e, stops)` | The compensation dial, in stops |
| `ctx.set_material_parameter(name, [r, g, b, a])` | `set_material_parameter(name, value)` | One `vec4` every material that names it multiplies by |
| `ctx.material_parameter(name)` | `material_parameter(name)` | Reads one back; unset reads as ones |

A focus pull is `set_camera_focus` called every tick with a number that moves; a street getting wet is one material parameter changing, which every material that names it follows on the next frame without any of them being rebuilt. See [Volumes and profiles](rendering.md#volumes-and-profiles) for setting the same things from the scene instead, and [Global material parameters](rendering.md#global-material-parameters) for how a material names one.

## Runtime meshes

Geometry made while the game runs (ABI 1.54, [ADR 0154](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0154-runtime-meshes.md)): a road laid along a curve, a fence the player drags out, a mesh rebuilt as it is edited. A runtime mesh is worn by an ordinary entity. It is drawn, lit and shadowed as an imported model is, and culled by its own bounds, which are recomputed whenever it changes.

| Rust | C++ | |
|---|---|---|
| `ctx.has_runtime_meshes()` | `has_runtime_meshes()` | Whether the host has these calls (ABI 1.54) |
| `ctx.create_mesh(&data)` | `create_mesh(data)` | Makes a mesh of a `MeshData`; `None` for data refused |
| `ctx.update_mesh(mesh, &data)` | `update_mesh(mesh, data)` | Replaces its geometry in place; every entity wearing it follows |
| `ctx.destroy_mesh(mesh)` | `destroy_mesh(mesh)` | Frees it; the entities wearing it stay, drawn with nothing |
| `ctx.material_asset("road/asphalt.material.ron")` | `material_asset(path)` | A material file as a `MaterialRef`, the same one each time |
| `ctx.create_material(&RuntimeMaterial { .. })` | `create_material(material)` | A material from a base colour, roughness, metallic, emissive and alpha, with an optional tiling texture and UV scale |
| `ctx.destroy_material(m)` | `destroy_material(m)` | Frees it; its wearers draw with the default material |
| `ctx.spawn_mesh(mesh, &[asphalt, paint], &t, MeshFlags::NONE)` | `spawn_mesh(mesh, materials, t, flags)` | Spawns an entity wearing it: submesh slot `i` wears `materials[i]` |
| `ctx.set_mesh_of(e, Some(mesh), &materials, flags)` | `set_mesh_of(e, mesh, materials, flags)` | Dresses an entity that is already there (`None` takes it off again) |

A `MeshData` holds `positions` and `normals` (one per vertex), `uvs` and `colors` (one per vertex, or none), `indices` (a triangle list, counter-clockwise front faces) and `submeshes`. Each submesh is a run of the indices with the material slot it wears. With no submeshes the whole mesh is one, wearing slot 0. `push_vertex`, `push_triangle` and `end_submesh` build one up, and `clear` empties it while keeping its memory for the next build. The host refuses data with no vertices, lists of different lengths, an index past the vertices, indices that are not whole triangles, a submesh outside the indices, or a value that is not finite.

A road segment is one mesh with a submesh per material:

```rust
let mut road = MeshData::default();
// ... asphalt triangles ...
road.end_submesh(0);
// ... lane dashes and edge lines, lifted a centimetre ...
road.end_submesh(1);
// ... kerbs and the raised sidewalk ...
road.end_submesh(2);
let mesh = ctx.create_mesh(&road)?;
let asphalt = ctx.create_material(&RuntimeMaterial {
    base_color: Color::rgb(0.08, 0.08, 0.085),
    roughness: 0.9,
    texture: Some("textures/asphalt.png".into()),
    uv_scale: [0.25, 0.25],
    ..Default::default()
})?;
let paint = ctx.create_material(&RuntimeMaterial {
    base_color: Color::rgb(0.9, 0.9, 0.85),
    roughness: 0.6,
    cast_shadows: false,
    ..Default::default()
})?;
let concrete = ctx.material_asset("materials/concrete.material.ron")?;
let entity = ctx.spawn_mesh(mesh, &[asphalt, paint, concrete], &Transform::default(), MeshFlags::COLLIDER);
```

When the player drags the road, rebuild that segment's `MeshData` and call `update_mesh`. The entity, its transform and its materials stay as they are.

- **When it shows.** What a frame makes or changes is uploaded at the end of that frame, all at once, after the frame's prefab spawns. Updating a mesh several times in one frame uploads it once. The data is copied when the call is made, so the `MeshData` can be reused straight away.
- **The entity.** A spawned entity is an ordinary one: `set_transform_of` works, including in the frame it was spawned, and `despawn` removes it. Meshes and materials belong to the world, not to the entities wearing them. They last until destroyed, whatever happens to those entities.
- **Colliders.** With `MeshFlags::COLLIDER` the entity also gets a fixed triangle collider of the mesh, so `raycast` and bodies hit it. The collider is made again whenever the mesh changes. A mesh keeps its triangles on the CPU only once an entity has asked for a collider of it.
- **Headless runs.** In a run without a renderer nothing is drawn, but colliders are made all the same. Screenshot and replay runs have a renderer, so they show runtime meshes.
- **Graphs.** Graphs have no nodes for these calls. A mesh is arrays built in a loop, which is code's work.

A sample that builds a curved, textured strip, rebuilds it every frame and removes it again is in `samples/runtime_mesh_rust`, with its scene in `samples/runtime_mesh_assets`.

## Terraforming

Changing a terrain's ground while the game runs (ABI 1.55, [ADR 0155](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0155-runtime-terraforming.md)): the bed of a road the player draws, a plot levelled under a building, a landscaping tool, a canal. Every terrain the edit reaches changes. `terrain_height_at` and the other queries answer with the new ground at once. Drawing, colliders and grass catch up at the end of the frame, once however many edits the frame made.

| Rust | C++ | |
|---|---|---|
| `ctx.has_terraforming()` | `has_terraforming()` | Whether the host has these calls (ABI 1.55) |
| `ctx.terrain_sculpt(&Sculpt::raise(at, 20.0, 3.0))` | `terrain_sculpt(sculpt)` | Works a circle of ground: `raise`, `lower`, `smooth`, `flatten` to a height, or `noise` |
| `ctx.terrain_flatten_path(&points, 10.0, 12.0, TerrainClear::ALL)` | `terrain_flatten_path(points, width, falloff, clear)` | Levels the ground along a path to each point's `y` across `width`, easing back over `falloff` metres either side |
| `ctx.terrain_paint("dirt", at, 8.0, 0.6, 1.0)` | `terrain_paint(layer, at, radius, hardness, amount)` | Paints a splat layer, by its name in the terrain's manifest, in a circle |

A `Sculpt` has a tool, a centre, a radius, a `hardness` (the part of the radius at full strength, beyond which the effect eases out to the edge), an `amount` (metres for raise, lower and noise; 0 to 1 for smooth and flatten), flatten's `target_height` in the world, noise's size and seed, and what to clear. Start from a constructor and change what you need:

```rust
ctx.terrain_sculpt(&Sculpt {
    hardness: 0.7,
    clear: TerrainClear::ALL,
    ..Sculpt::flatten(plot_centre, 18.0, road_height)
});
```

`TerrainClear::TREES` and `TerrainClear::GRASS` (or `ALL`) remove painted trees and grass from the changed ground. A path clears across its width and the inner half of its falloff.

A road over hills is a profile that follows the ground but climbs no steeper than the road may, levelled into it:

```rust
let ground: Vec<f32> = points.iter().map(|p| ctx.terrain_height_at(p.x, p.z)).collect::<Option<_>>()?;
let heights = grade_limited(&ground, spacing, 0.08); // smooth, then no more than 8 m a hundred
let profile: Vec<Vec3> = points.iter().zip(heights).map(|(p, h)| Vec3::new(p.x, h, p.z)).collect();
ctx.terrain_flatten_path(&profile, road_width + 2.0, 14.0, TerrainClear::ALL);
// ...then lay the road's runtime mesh along `profile`.
```

`samples/terraform_rust` does this across the island of the terrain sample, flattens a building plot beside the road and raises a mound over a second.

Changes last while the game runs, through a tile streaming out and back in. They are never written to the terrain's files. A project can have them in its save slots ([Saving what was built](#saving-what-was-built)); one that doesn't keeps what it did (its roads, its plots, the landscaping steps it took) and does it again after loading. The same edits on the same terrain give the same ground, so a replay or a lockstep game agrees too. Each frame's edits rebuild the colliders of the tiles they touched and regrow those tiles' grass and trees. The sample's whole road (900 metres, 38 wide with its shoulders, on a terrain of 1-metre cells), with its painted verges and plot, took about 40 ms of one frame in a debug build; its mound, sculpted every frame for a second, added about 2 to 3 ms a frame. Navigation baked ahead of time (`ackee nav bake`) does not follow the new ground: bake it again after shaping a level, or keep agents off ground the game changes. In a networked game, every machine must make the same edits: the server's gameplay, or each client's, as with runtime meshes.

### Holes and tunnels

Since ABI 1.60 ([ADR 0160](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0160-tunnels.md)) a game can go under its terrain. Give `terrain_tunnel_create` the path of a road or a railway and a radius:

```rust
let tunnel = ctx.terrain_tunnel_create(&path, 5.0, &[lining, road, outside]);
```

```cpp
const auto tunnel = terrain_tunnel_create(path, 5.0f);
```

`path` is the middle of the floor. The tunnel is twice the radius wide and one and a half times it tall. Wherever the path runs into a hillside the ground is cut open and the cut framed, and the tube between has a lining, a floor and a collider. Ground over the tube isn't touched, so it can be built on. A path through several hills makes one tunnel of several tubes, and one that ends inside a hill has one opening. Materials are the lining's, the floor's and the outside's; where there are fewer the tunnel is concrete. The answer is nothing when no hill on the path is high enough to hold the tube, and for a stretch steeper than one in one.

The tunnel is an entity. `terrain_tunnel_remove` or a despawn takes it away and closes the ground, except for holes that were there before it or that another tunnel needs. Systems find tunnels with the query term [`Tunnel`](data-and-systems.md#engine-components), and writing its `radius` builds it again. The rule `terrain.tunnels` does both, at the end of the frame, and can be switched off.

Inside, the sky's light falls off with the distance from an opening, and the ground stays dry and free of snow. Hang lights in it, as the sample does. The 32 stretches of tunnel nearest the camera count; a gentle bend takes 10 to 20.

Where a hill rises gently the tube breaks the surface over a long way, and that stretch shows as a long shell. Level a cutting to where the hill is steep first, with `terrain_flatten_path`. Terraforming over a tunnel's openings afterwards doesn't reshape them: remove the tunnel and build it again.

| Call | What it does |
| --- | --- |
| `terrain_cut_holes(center, radius)` | Takes the ground away in a circle: not drawn, not collided with, no height there, trees and grass gone |
| `terrain_fill_holes(center, radius)` | Gives it back at the height it had, without the trees and grass |
| `terrain_is_hole_at(x, z)` | Whether a point is over a hole, where `terrain_height_at` has nothing but the map goes on |
| `terrain_set_xray(amount)` | Shows what is under the ground: 0 is a solid ground, 1 none. Trees and grass hide from one half on |

Holes and tunnels are saved where the project asks for it ([Saving what was built](#saving-what-was-built)). `samples/tunnels_rust` takes a road through the island's highest hill, with X for the underground view and R to remove the tunnel and build it again.

### Filling and draining water

Since ABI 1.61 ([ADR 0161](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0161-the-illusion-of-water.md)) a game can pour water, raise it and let it out. Say where, how high and how fast:

```rust
let lake = ctx.water_fill(point, 24.0, 0.5); // to a height of 24 m, half a metre a second
```

```cpp
const auto lake = water_fill(point, 24.0f, 0.5f);
```

The water runs to the lowest ground it can reach from there and rises. When it tops a ridge, the hollow beyond fills before the whole rises on. It stops at the level asked for, or where it would run off into the sea. With a rate of 0 it is there at once. The ground needs to be a terrain, and lower than the level at that point; otherwise the answer is nothing.

It follows the ground. Dig beside it and it runs in; raise a dam across it and there are two bodies, each with its own level; take the dam away and they join. This isn't a simulation of a fluid: a body has one level, and nothing flows downhill where it couldn't stand.

| Call | What it does |
| --- | --- |
| `water_set_level(body, level, rate)` | Sends a body to another level: a flood, a reservoir, a drained dock. A lake or an ocean from the scene too, which keeps its outline, but not a river |
| `water_level_of(body)` | Where its surface is now, without waves |
| `water_set_look(body, color, clarity)` | Its colour, and the metres of it through which almost nothing is seen: mud, algae, a spill |
| `water_add_inflow(body, point, direction, strength, width)` | Shows water pouring in: a falling sheet, foam where it lands, and a current that carries what floats. It adds no water. Up to 16 to a body |
| `water_clear_inflows(body)` | Stops them |
| `water_remove(body, rate)` | Drains it and despawns it when it is dry |
| `water_body_at(x, z)` | The body over a point, such as the far side of a dam |
| `water_keep_out(points, width, on)` | Keeps every ocean off a strip of ground, or lets it back |

An ocean covers all ground below its level, and a trench dug near the shore has the sea in it at once. Call `water_keep_out` along the trench first, dig, and then fill it with `water_fill` when the time comes. The sea ends in a straight cut there, so leave a bank standing at the mouth.

Bodies are entities. Systems find them with the query term [`WaterBody`](data-and-systems.md#engine-components), and what is in water with `InWater`:

```rust
#[system(stage = update, on_event = "water.Enter")]
fn splash(events: Events) {
    for event in events.iter() {
        let Some(WaterEvent { body }) = event.data() else { continue };
        // `event.entity()` fell into `body`.
    }
}
```

`water_height_at` and the calls beside it answer for poured water from the next fixed step; buoyancy and swimming work in it too. Ground that water leaves stays dark and dries as it does after rain, in a scene with weather. Pouring a body, and changing the ground under it, costs by its area: about 40 ms for a square kilometre of 1-metre cells in a development build. A body covers at most about a million cells. It is saved where the project asks for it ([Saving what was built](#saving-what-was-built)); otherwise keep what you poured and pour it again after loading. In a networked game every machine must make the same calls.

`samples/canal_rust` digs a dock at the island's shore and lets the sea in, with F to drain and fill it and M to muddy it.

### Roads and junctions

Since ABI 1.62 ([ADR 0162](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0162-large-editable-worlds.md)) a game can build roads along a curve. Give it the points and what the road looks like cut across:

```rust
let profile = RoadProfile::kerbed(8.0, 1.5, 0.15); // 8 m wide, edges 1.5 m wide and 15 cm high
let road = ctx.road_build(&[a.into(), b.into(), c.into()], &profile);
```

```cpp
const auto profile = ackee::RoadProfile::kerbed(8.0f, 1.5f, 0.15f);
const std::array<ackee::RoadPoint, 3> points{{{a}, {b}, {c}}};
const auto road = road_build(points, profile);
```

`RoadProfile::flat` is a plain strip, and `section` takes any shape from left to right: a railway bed, a canal towpath, a street with a middle strip. Each strip names one of the `materials`. A point's `bank` tilts the road there.

What holds it up follows from the ground. Near it, the road has sides that go down into it and a wall where it cuts a slope. More than `bridge_above` over it, it is a deck on supports every `support_spacing` metres. More than `buried_below` under it, the hill is left alone, for a [tunnel](#holes-and-tunnels) along the same points. With `level_ground`, which the profiles set, the ground under it is levelled first and cleared of trees.

`road_junction_build` joins roads that stop short of each other:

```rust
let junction = ctx.road_junction_build(&[north, east, west], &[], 0, 0.4, true);
```

It takes 2 to 16 roads, paves between the strips whose slot is given (0 here), carries the edges round the corners and draws stop lines. Leave about the road's own width between an end and the middle.

Roads and junctions are entities, found with the query terms [`Road` and `RoadJunction`](data-and-systems.md#engine-components). Despawn one to remove it; the levelled ground stays. A road doesn't follow later changes to the ground under it.

### Ground to build on

```rust
let plot = GroundArea::new(center, Vec2::new(16.0, 14.0), yaw);
if let Some(ground) = ctx.terrain_buildable(&plot) && ground.is_clear() {
    ctx.terrain_level_area(&plot, ground.mean, 5.0, TerrainClear::ALL);
}
```

`terrain_buildable` changes nothing. Its report says everything that stands against building there: `off_terrain`, `too_steep`, `under_water`, `over_hole`, `out_of_bounds`, and `blocked_by`, something that stands in the way. It also has the ground's lowest, highest and mean height and its steepest slope. Colliders are seen from the tick after they are made.

`terrain_import_heightmap` lays a PNG, TIFF, EXR or RAW file from the assets on the ground: say where its middle is, the metres it covers, the metres from its darkest to its brightest, and which value is sea level.

### Data overlays

An overlay colours the world by a grid of your own numbers: noise, water supply, land value.

```rust
ctx.overlay_set("noise", &OverlayGrid {
    columns: 64, rows: 64, origin, cell: 8.0,
    values: &levels, colors: &[GREEN, YELLOW, RED],
    low: 30.0, high: 90.0, smooth: true, heights: None,
});
ctx.overlay_show(Some("noise"), 0.6);
```

A cell whose value is not a number is left as it is. One overlay shows at a time, and `overlay_show(None, 0.0)` (an empty name in C++) hides it. `heights` limits it to a band of world heights, for pipes seen with `terrain_set_xray`. `overlay_legend` draws the colours with a label at each end; call it each frame the overlay is up. Ground and what stands on it are tinted alike.

### World bounds

`world_set_bounds` says which part of the world gameplay may change. Terraforming stops at the edge, and a road, a tunnel or poured water outside is refused. Call it again with a larger area to let the world grow. `world_bounds` reads it back.

### Saving what was built

Set `save_world_edits = true` under `[game]` in `ackee.toml`, and `save_game` keeps the changed ground, holes, tunnels, roads, junctions, poured water, moved water levels, kept-off strips and the world's bounds. Loading puts them back before the scene's components start. Only what changed is written. Overlays aren't kept: set them again from your own numbers. In a component, don't build again what the save already holds: check a saved property or global first.

`samples/roads_rust` and `samples/roads_cpp` build three roads, a bridge and a junction on the island and level plots beside them, with O for an overlay of how steep the ground is.

## Lanes and traffic

ABI 1.63. Lanes are one-way lines that drivers keep to. Drivers are entities the rule `traffic` moves along them: they keep their distance, take turns where ways cross, change lanes and find their way.

```rust
let lanes = RoadLanes { forward: 2, backward: 2, lane: LaneProfile { speed: 14.0, ..Default::default() }, ..Default::default() };
for road in roads {
    ctx.lanes_from_road(road, &lanes);
}
ctx.lanes_join(junction, 8.0);

let car = ctx.spawn_prefab("prefabs/car.ron", &Transform::default());
let profile = DriverProfile { length: 4.2, height: 0.6, seed: 7, ..Default::default() };
ctx.traffic_driver_add(car, LanePlace::new(home, 12.0), &profile);
ctx.traffic_driver_go(car, Some(LanePlace::new(work, 40.0)));
```

The same calls are methods of `Component` in C++.

| Call | |
|---|---|
| `lane_add`, `lane_connect`, `lanes_beside` | A lane through points; a way from the end of one into another; two lanes that drivers may change between |
| `lanes_from_road`, `lanes_join` | The lanes of a road from `road_build`, and the ways over a junction. They go when it goes |
| `lane_set_open`, `lane_set_speed`, `lane_remove` | A closed lane is not entered: a light, a barrier, works |
| `lane_state`, `lane_nearest`, `route_find` | A place along a lane and how full it is; the lane nearest a point; the quickest way between two places |
| `traffic_driver_add`, `traffic_driver_go`, `traffic_driver_remove` | Puts an entity in the traffic, sends it to a place, takes it out. One that is not sent anywhere wanders |
| `timetable_add`, `traffic_driver_keep` | Stops called at round and round, and a driver that keeps to them |
| `traffic_set_physics` | Drivers that are vehicles are driven by the physics within so many metres of a camera |

`kinds` says who may use a lane, as bits whose meaning is yours: bit 0 for cars, bit 1 for trams. A driver uses the lanes that share a bit with it. Where ways cross, the lane with the greater `priority` goes first, and a driver that has waited long goes before one that has not. A light is a game's own timer that closes the ways on from some lanes and opens them from others.

The entity's position follows from its driver, so don't move it yourself: write to its [`TrafficDriver`](data-and-systems.md#the-engines-own-data) instead. `arrived()` says it stands where it was sent, `waiting()` that it waits its turn, and `lost()` that no way leads there. `height` is how far the entity's origin is over the lane. An entity with a parent cannot drive.

Drivers see each other and vehicles that are not in the traffic, such as the player's. They don't see people or things lying on the road: close the lane, or write to the driver.

A scene file holds lanes under `lanes` and a driver under its entity's `traffic`. Saves hold both when the scene had lanes or the project sets `save_world_edits`. Lanes laid on roads the game built need `save_world_edits`, which brings the roads back with them.

`samples/traffic_rust` and `samples/traffic_cpp` lay lanes on four roads and their crossing, with cars that wander, one that is sent from place to place, a bus with a timetable and a light.

### A whole network from a file

ABI 1.65 ([ADR 0166](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0166-large-open-worlds.md)). A `*.roads.ron` among the assets says what the roads of a town or a country look like, where they meet and where they go:

```ron
// town.roads.ron
(
    styles: {
        "street": (
            // Left to right: metres from the middle, metres up, and the material's slot.
            section: [(-5.5, 0.15, 1), (-4.0, 0.15, 1), (-4.0, 0.0, 0), (4.0, 0.0, 1), (4.0, 0.15, 1), (5.5, 0.15, 1)],
            materials: [Some(File("materials/asphalt.material.ron")), Some(File("materials/kerb.material.ron"))],
            stop_line: 0.4,
            level_ground: true,
            lanes: Some((forward: 1, backward: 1, speed: 13.0)),
            map: 1, // a number of your own, for the map
        ),
    },
    nodes: [(id: 1, at: (0.0, 21.5, 0.0)), (id: 2, at: (180.0, 22.0, 0.0)), (id: 3, at: (180.0, 20.0, 240.0))],
    roads: [
        (id: 1, style: "street", from: 1, to: 2),
        (id: 2, style: "street", from: 2, to: 3, through: [(210.0, 21.0, 120.0)]),
    ],
)
```

Put it in the world with `road_network: Some((file: "town.roads.ron", reach: 400.0))` on a scene's entity, or while playing:

```rust
let town = ctx.road_network_load("town.roads.ron", 400.0)?;
```

```cpp
const auto town = road_network_load("town.roads.ron", 400.0f);
```

Its lanes are there at once, all of them, so routes and traffic cross the whole map. Its roads and junctions, with their colliders, are built within `reach` metres of a streaming source and taken away behind it; at 0 they are all built. Places are absolute, so where the entity stands doesn't matter. Despawning it takes the network away.

| Call | |
|---|---|
| `road_network_roads` | Each road's id, nodes, length, width and `map` number, and its entity while it is built |
| `road_network_nodes` | Each node's place, how many roads meet there, and its junction while it is built |
| `road_network_line` | A road's line, or one beside it, for a map |
| `road_network_lanes` | A road's lanes: those the way it goes, then those back |

The query term [`RoadNetwork`](data-and-systems.md#the-engines-own-data) has the totals and a `reach` that systems may write. A save keeps which file it was and which ground it has levelled, with the traffic on it. `ackee package` checks the file. The editor doesn't draw the roads until the scene plays.

`samples/road_network_rust` and `samples/road_network_cpp` fly over a town of 17 roads with a car on every lane, and draw its map and a route across it.

## Building and sharing

ABI 1.64. Placing things on grids and snap points, gates that count rounds, and packages players save, check and share have a page of their own: [Building and sharing](player-content.md).

## Game state

| Rust | C++ | |
|---|---|---|
| `ctx.global(name)` / `ctx.set_global(name, v)` | `global(name)` / `set_global(name, v)` | Shared numbers, saved with the game |
| `ctx.save_game(slot)` / `ctx.load_game(slot)` | `save_game(slot)` / `load_game(slot)` | Applied at the end of the frame |
| `ctx.save_exists(slot)` / `ctx.save_peek(slot, name)` | `save_exists(slot)` / `save_peek(slot, name)` | A global as a slot's save holds it, without loading the save: what a slot menu shows (ABI 1.12) |
| `ctx.quit()` | `quit()` | Closes the game at the end of the frame (ABI 1.12) |
| `ctx.setting(name)` / `ctx.set_setting(name, v)` / `ctx.clear_setting(name)` | `setting(name)` / `set_setting(name, v)` / `clear_setting(name)` | Player settings: numbers kept between runs, apart from any save (ABI 1.13) |
| `ctx.reload_scene()` | `reload_scene()` | Puts the startup scene back as its file has it, at the end of the frame (ABI 1.13) |
| `ctx.load_scene(path)` | `load_scene(path)` | Replaces the scene with another scene file, at the end of the frame, and makes it the one `reload_scene` puts back (ABI 1.16) |
| `ctx.graphics(name)` / `ctx.set_graphics(name, v)` | `graphics(name)` / `set_graphics(name, v)` | A graphics setting by name, for an options menu: `dynamic_gi`, `reflections`, `ray_traced_reflections`, `ambient_occlusion`, `bloom`, `tonemapping`, `reflection_resolution`, `anti_aliasing`, `upscaler_quality`, `sharpness`, `ray_reconstruction`, `dlss_model`, `toon`, `outline`, `frame_generation`, `dynamic_resolution`, `dynamic_resolution_budget`, `dynamic_resolution_min`, `dynamic_resolution_max`, `exposure`, `virtual_geometry_error`, `render_scale`, `room_culling`, `mega_geometry` (RTX Mega Geometry, on by default where the GPU has it), `opacity_micromaps` (masked meshes traced through opacity micromaps, on by default where the GPU has them), `vsync`, `vsync_mode`, `frame_rate_limit`, `motion_blur` (0 off, else a strength on the scene's shutter up to 2), `backend` (from the next start); and, read-only, `upscaler_available_fsr`, `upscaler_available_dlss`, `upscaler_available_ray_reconstruction`, `dlss_model_active`, `ray_reconstruction_model_active`, `frame_generation_available`, `dynamic_resolution_scale`, `present_mode`, `present_mode_available_fifo` (and `_fifo_relaxed`, `_mailbox`, `_immediate`), `display_refresh_rate`, `tier` (2 Full, 1 Downlevel; 0 on a host that predates it), `rooms_reached` (the rooms the last frame reached, 0 where it did not cull), `mega_geometry_available`, `mega_geometry_active` (whether the last frame traced virtual models through their clusters), `opacity_micromaps_available`, `backend_active`, `backend_fell_back`, `backend_available_vulkan` and `backend_available_dx12` (ABI 1.11) |
| `ctx.resolution()` / `ctx.set_resolution(w, h)` | `resolution()` / `set_resolution(w, h)` | The window, in physical pixels; a change applies at the end of the frame (ABI 1.11) |
| `ctx.window_mode()` / `ctx.set_window_mode(WindowMode::BorderlessWindow, Some(1), Some((1600, 900)))` / `ctx.set_fullscreen_mode(None, DisplayMode::new(2560, 1440, 144_000))` | `window_mode()` / `set_window_mode(ackee::WindowMode::BorderlessWindow, 1u, 1600, 900)` / `set_fullscreen_mode(std::nullopt, {2560, 1440, 144000})` | How the window covers the screen -- windowed, a borderless window, borderless or exclusive fullscreen -- and on which monitor; a change applies at the end of the frame, and exclusive fullscreen the platform refuses is borderless fullscreen instead. `None`/empty without a window (ABI 1.20) |
| `ctx.monitors()` / `ctx.display_modes(monitor)` | `monitors()` / `display_modes(monitor)` | The monitors the window can be on (name, position, size, refresh, scale, primary, whether the window is on it) and the display modes exclusive fullscreen can switch one to, each size and refresh once, smallest first (ABI 1.20) |
| `ctx.consent(Sharing::CrashReports)` / `ctx.set_consent(Sharing::Telemetry, true)` / `ctx.crash_reports_pending()` | `consent(ackee::Sharing::CrashReports)` / `set_consent(ackee::Sharing::Telemetry, true)` / `crash_reports_pending()` | What the player agreed to share: crash reports and telemetry, each `Unset` until asked; an answer is kept in their settings and acted on from the end of the frame. Ask in your own screens and set `[privacy] prompt = "game"`, or let the engine ask on first launch ([Logs, crash reports and telemetry](crash-reports.md); ABI 1.21) |
| `ctx.set_status(text)` | `set_status(text)` | Status line (shown in the window title) |
| `ctx.elapsed()` | `elapsed()` | Seconds of game time since the game started: it stands still while the game is [paused](#pausing-slow-motion-and-preloading) |
| `ctx.random()` / `ctx.random_range(min, max)` | `random()` / `random_range(min, max)` | Seeded by the scene's `environment.seed` |

**Saves can't be half written.** A slot is written to a temporary file beside it, flushed and
renamed over the slot, and the slot it replaces is kept as `<slot>.ron.bak`; a crash or power
cut in the middle leaves one of the two whole. Each slot starts with a line recording the
project's `[game] save_version` (from `ackee.toml`, 0 when not set) and a checksum of the rest.
`save_peek(slot, "@version")` reads the version without loading the slot, so a game can
migrate an older save or refuse it. Loading checks the checksum: a damaged slot loads its
`.bak` instead, and the log says why (an error, so the editor's Problems panel lists it).
Saves written before this still load, unchecked, as version 0.

Use the engine's random generator instead of your language's. It is seeded from the scene, so a
recorded input plays out the same way every time, in both languages.

## Pausing, slow motion and preloading

| Rust | C++ | |
|---|---|---|
| `ctx.set_paused(true)` / `ctx.paused()` | `set_paused(true)` / `paused()` | Stops the game's clock from the next frame on, and starts it again (ABI 1.23) |
| `ctx.set_time_scale(0.5)` / `ctx.time_scale()` | `set_time_scale(0.5f)` / `time_scale()` | Runs the game's clock at a multiple of real time, in [0, 100] (ABI 1.23) |
| `ctx.real_dt()` | `real_dt()` | The frame's real duration in seconds, paused or not (ABI 1.23) |
| `ctx.clock()` | `clock()` | The date and time: seconds since 1970 in UTC and the local offset, with `utc()` and `local()` as a `DateTime` (ABI 1.53; see *The date and time* below) |
| `ctx.preload(&["prefabs/boss.ron"])` | `preload({"prefabs/boss.ron"})` | Decodes assets and what they name on the engine's I/O workers; returns how many it took (ABI 1.23) |
| `ctx.asset_state(path)` / `ctx.preload_progress(&paths)` | `asset_state(path)` / `preload_progress(paths)` | How far a preload got (`AssetState::None`, `Loading`, `Ready`, `Failed`), and how much of a list is done, 0 to 1 (ABI 1.23) |

**Pausing.** A paused game's clock stands still: `dt` is zero, no fixed ticks run (so no
`on_fixed_tick`, no physics), and everything that moves by the game's time holds still with it --
animators, particles, sprites, the weather and its wind, foliage, hair and cloth -- while
`on_tick` goes on running, for the pause menu, which animates by `real_dt()`. Unpaused, the
world goes on from exactly where it stopped: a run with a pause in it simulates what the same
run without the pause does. Auto-exposure adapts by real time, so a scene paused mid-adaptation
settles rather than freezing. Sounds keep playing (a pause menu usually wants its music; pause
the loops yourself if it should not), and delayed one-shots, which are counted in fixed ticks,
wait.

**Slow motion.** `set_time_scale(0.5)` runs the clock at half speed: `dt` is half the frame's
time, and the fixed tick keeps its length (1/60 s by default) and runs as many times as the
scaled time holds -- thirty a second -- so slow motion simulates exactly what real time does,
step for step. The scale is rounded once over the run rather than frame by frame, so half speed
is exactly half. It is a multiplier of its own and leaves the fixed step's rate alone, which
netplay owns. Both the pause and the scale are refused in a network session (every peer steps
the same ticks in the same time), and a session that starts lets go of them.

```rust
impl Behaviour for PauseMenu {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if ctx.action_pressed("Pause") {
            let paused = !ctx.paused();
            ctx.set_paused(paused);
        }
        if ctx.paused() {
            self.fade = (self.fade + ctx.real_dt() * 4.0).min(1.0);
        }
    }
}
```

```cpp
void on_tick(float) override {
    if (action_pressed("Pause")) {
        set_paused(!paused());
    }
    if (paused()) {
        fade = std::min(fade + real_dt() * 4.0f, 1.0f);
    }
}
```

**Preloading.** A boss's first spawn decodes its models and textures in the frame it comes,
which for a 40 MB creature is a long frame (see [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#preloading-phase-32b)).
`preload` asks for that decoding ahead of time, on the engine's I/O workers, while the game goes
on: a prefab or a scene with every model, material texture and sprite image it names, a
character with its levels of detail, a material file, or one model or image. Asked for in a
countdown or a loading screen, the spawn later finds everything decoded and only uploads it to
the GPU. A spawn of something still preloading waits for it, so what a frame holds never depends
on how fast the disk was; a fixed-step run (a replay, a capture) finishes its preloads at the end
of the frame that asked, so what `asset_state` says is the same on every run. Preloads belong to
the scene that asked for them and are let go once another scene has replaced it (after that
scene has spawned, so a loading screen can preload the next level). A path that is not there, or
not an asset, is `Failed`, and the log says why.

```rust
const BOSSES: [&str; 2] = ["prefabs/enemies/foreman.ron", "prefabs/enemies/lodeworm.ron"];
// In the countdown:
ctx.preload(&BOSSES);
// In a loading screen:
let bar = ctx.preload_progress(&BOSSES);
```

```cpp
static constexpr std::array<std::string_view, 2> bosses{"prefabs/enemies/foreman.ron",
                                                        "prefabs/enemies/lodeworm.ron"};
preload(bosses);
const float bar = preload_progress(bosses);
```

## Input

| Rust | C++ |
|---|---|
| `ctx.action_down("Jump")` / `ctx.action_pressed("Jump")` | `action_down("Jump")` / `action_pressed("Jump")` |
| `ctx.axis("MoveRight")` | `axis("MoveRight")` |
| `ctx.key_down(Key::Space)` / `ctx.key_pressed(Key::Space)` | `key_down(ackee::Key::Space)` / `key_pressed(...)` |
| `ctx.mouse_position()` | `mouse_position()` |
| `ctx.mouse_down(MouseButton::Left)` / `ctx.mouse_pressed(...)` | `mouse_down(ackee::MouseButton::Left)` / `mouse_pressed(...)` |
| `ctx.mouse_delta()` | `mouse_delta()` |
| `ctx.capture_mouse(true)` | `capture_mouse(true)` |

`mouse_delta` is the mouse's raw motion this frame, in counts, which keeps coming when the
cursor is held still at the middle of the window: it is what mouse look reads.
`capture_mouse(true)` hides the cursor and holds it in the window, and `false` lets it go, for
menus (both ABI 1.12). A game that uses Esc for its own menu sets `close_on_escape = false`
under `[window]` in `ackee.toml`.

**Player settings** are what an options menu keeps: key bindings, volume, the graphics a
player chose. They are not globals, because globals belong to a save - they are written
into every save and replaced by every load - and a player's options have to outlive every
save, survive a load, and be there before there is a save at all. `setting(name)` is nothing
until something has been stored under the name, which is how to tell "never set" from zero and
fall back to a default. The engine reads them from `player_settings.ron` in the save
directory before the first frame and writes the file at the end of any frame that changed
one; storing what is already there writes nothing.

The file is written through `player_settings.ron.tmp` and renamed into place, so a crash or a
power cut while writing leaves the last whole file. Each start that reads the file whole copies
it to `player_settings.ron.bak`; a file that is there but does not parse gives way to that
backup rather than to defaults.

**Settings of the machine** are kept apart, in `device_settings.ron` beside it: the graphics
settings made by name (`scalability.*`), the GPU backend (`ackee.backend`), and anything a game
stores under a name starting `device.` (`device.mygame.window`, say). Gameplay reads and writes
them with the same `setting` and `set_setting`; only the file differs. A store's cloud should
sync `player_settings.ron` alone (on Steam, an Auto-Cloud pattern of exactly that name), so a
player's progress and preferences follow them from a desktop to a handheld while each keeps its
own resolution, upscaler and ray tracing. A `player_settings.ron` from before the split keeps
its device settings on the first start, and the next write moves them out.

**`reload_scene`** is for New Game and for going back to a title screen: everything the
scene file has, where the file has it, whatever a fight has done to it since. The scripts go
with the rest and begin play again, so the code that asks is not the code that wakes up.
What passes between them is a global the scene does not name: the globals the scene names
go back to the file's values, and any others are carried over. Set one before the reload,
read it in `on_begin_play`. Player settings and graphics settings are not part of a scene
and are untouched. If a save and a reload are asked for in the same frame the save is of
the scene as it was; if a load is, the load comes last and wins.

**`load_scene`** is the same thing with a different file, for a game with more than one
level: `ctx.load_scene("level_02.ron")`, a path relative to the asset directory. The globals
the new file does not name are carried over exactly as a reload carries them, which is how
the level that is leaving tells the one that is arriving what the player is carrying and how
they did; and the file becomes the scene `reload_scene` puts back, so a restart restarts the
level being played and not the one the game started on. A file that is missing or does not
parse is found out at the end of the frame, when it is read: the engine logs it and leaves
the scene as it was. A save holds its scene whole, so loading one brings back the level it
was made in without any of this.

Whichever of the three replaced the scene, the meshes and material textures that only the
old scene used are freed once the new one has spawned; what both use stays loaded and is not
uploaded again. A campaign's GPU memory is then what the level being played needs, not every
level played since the game started.

A graphics setting is not written to the renderer. The renderer's settings belong to the blend
of the scene's `environment` and the [render volumes](rendering.md) the camera is inside, which
is worked out every frame; what `set_graphics` sets is that blend's last layer, so the player's
choice is on top of whatever the scene and its volumes say. It takes hold in the frame it is
set in, and it outlives a `load_game`, which brings a scene's own `environment` back with it.

`render_scale` is the size the scene is rendered at over the size of the window, from 0.25 to
2. The composite scales the scene to the window and the UI is drawn afterwards at the window's
own size, so text stays sharp at any scale. A game that offers "render at 1080p" sets the scale
to 1080 over the window's height, and sets it again when the window changes. Debug lines are
only drawn at a scale of 1.

**Upscalers** are more values of `anti_aliasing`: 0 none, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS.
`upscaler_quality` is how far below the window FSR or DLSS draws (0 Native, 1 Quality, 2
Balanced, 3 Performance, 4 Ultra Performance), `sharpness` is FSR's sharpening from 0 to 1, and
`ray_reconstruction` lets DLSS denoise traced reflections where it can; all three blend like
`anti_aliasing` does. While an upscaler is chosen `render_scale` reads the scale it draws at, and
setting it overrides the quality mode's, up to 1. Asking for DLSS on a machine without it is not
refused — the frame draws with FSR — so a menu reads `upscaler_available_dlss` (and
`upscaler_available_ray_reconstruction`) first to know what to offer. `upscaler_available_fsr`
is always 1.

`frame_generation` is written to the renderer rather than blended, and read back as written on
any machine; only a window on the Full tier acts on it, which `frame_generation_available` says.
`dynamic_resolution` is written the same way and acted on only by a window outside a replay: it
moves the render scale between `dynamic_resolution_min` and `dynamic_resolution_max` (0.25 to 2,
0.5 and 1 by default; a bound set past the other moves it) to hold `dynamic_resolution_budget`
milliseconds of GPU time a frame (1 to 1000, 16.6 by default). `dynamic_resolution_scale` is
read-only and says the scale in use, which is the fixed one wherever the controller does not
run. While it runs `render_scale` reads the controller's scale, and a scale written by name waits
until dynamic resolution is turned off.
See [Upscaling and frame generation](upscaling.md#from-gameplay) for an options menu written
with them in both languages.

### V-Sync and the frame rate limit

`vsync`, `vsync_mode` and `frame_rate_limit` are written to the renderer too, read back as
written on any machine, and acted on only by a window. They take effect at once, in a menu or in
the middle of a fight, without the window being made again. None of them changes what the game
computes: a replay steps its fixed delta whatever the display does.

| Name | Values |
|---|---|
| `vsync` | 1 on, 0 off. On waits for each refresh (FIFO). Off does not wait and does not tear where the GPU can avoid it (Mailbox, and Immediate where there is no Mailbox). Reads 1 for `vsync_mode` 1 and 2. Starts as `[window] vsync` or `--no-vsync` |
| `vsync_mode` | 0 off (Mailbox, Immediate), 1 on (FIFO, the default), 2 adaptive (FIFO relaxed: a frame that misses a refresh is shown at once, torn), 3 tearing (Immediate, Mailbox): the least latency. Each falls back to the next mode the surface has, and to FIFO |
| `frame_rate_limit` | Frames a second, 1 to 1000, or 0 for no limit (the default; `--frame-rate-limit` for the first frame). It counts **rendered** frames: with frame generation on, twice as many are presented. With V-Sync on and a limit at or above the display's refresh, V-Sync governs; below it, the limit does |
| `present_mode` | Read-only: the present mode in use, 1 FIFO, 2 FIFO relaxed, 3 Mailbox, 4 Immediate; 0 without a window |
| `present_mode_available_fifo`, `_fifo_relaxed`, `_mailbox`, `_immediate` | Read-only: 1 where the window's surface offers that present mode |
| `display_refresh_rate` | Read-only: the refresh rate of the display the window is on, in hertz; 0 where it is not known (headless, or a platform that does not say) |
| `low_latency` | The GPU driver's low latency mode ([NVIDIA Reflex](low-latency.md)): 0 off (the default), 1 on, 2 on with boost. Kept on any machine and acted on by a window whose driver has the mode; while it is on the driver paces the frames and keeps `frame_rate_limit` itself. Starts as `[window] low_latency` or `--low-latency` |
| `low_latency_available` | Read-only: 1 where the window has NVIDIA Reflex, 0 where it has no low latency mode (`low_latency_reason()` says why) |
| `latency_ms`, `latency_driver_ms` | Read-only, in milliseconds: the engine's own measure of latency, from a frame's input being read to its present returning; and the driver's, from the simulation's start to the GPU finishing the frame, 0 until the driver has reported |

The limiter waits after a frame is presented and before the next one reads its input, so it
adds no latency beyond the frame's own work, and it holds its rate to within a few hundredths of
a millisecond on Windows. See [ADR 0058](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0058-frame-pacing.md)
for how, and what it does with frame generation.

### The GPU backend

Which API the window renders with — Vulkan or Direct3D 12 on Windows — is a setting by name too,
and **the one that needs a restart**: a renderer cannot move to another backend while it runs,
so `backend` is the choice for the *next* start. It is kept with the player's settings
(`player_settings.ron`, under `ackee.backend`) the moment it is set, and the player reads it
before it opens the window. An options menu says so ("takes effect when the game restarts") and
reads `backend_active` to show what is running now. The same numbers need no new ABI: they go
through `graphics` and `set_graphics` like every other name.

| Name | Values |
|---|---|
| `backend` | The backend for the next start: 0 auto (Vulkan on Windows, the default measured in [ADR 0066](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0066-direct3d-12-as-a-first-class-backend.md)), 1 Vulkan, 2 Direct3D 12. NaN hands the choice back to `[window] backend`. Reads the saved choice, or what this run was started with |
| `backend_active` | Read-only: what this run renders on, 1 Vulkan, 2 Direct3D 12, 3 GL, 4 Metal, 5 WebGPU |
| `backend_fell_back` | Read-only: 1 where the backend asked for did not come up and the window fell back to another (the log says why) |
| `backend_available_vulkan`, `backend_available_dx12` | Read-only: 1 where this machine has a GPU on that backend. The one running is known at once; the other is asked once, the first time a menu reads it, which takes a moment |

`WGPU_BACKEND` in the environment overrides every choice, as it always has. Only the window
takes the setting: `--screenshot`, `--simulate`, parity runs and the editor keep rendering on
what `WGPU_BACKEND` and wgpu's defaults give them.

See [Input](input.md).

## The date and time

`clock()` is the wall clock (ABI 1.53), for stamping a save and showing a clock:

```rust
if let Some(clock) = ctx.clock() {
    ctx.set_global("save_time", clock.unix_seconds as f64);   // what to keep
    let at = clock.local();                                    // what to show
    let label = format!("{} {:02}:{:02}", at.iso_date(), at.hour, at.minute);
}
// Later: how long ago was that?
let ago = ctx.clock().map(|now| now.seconds_since(saved_at));
```

```cpp
if (const auto now = clock()) {
    set_global("save_time", static_cast<double>(now->unix_seconds));
    const ackee::DateTime at = now->local();
    const std::string label = std::format("{} {:02}:{:02}", at.iso_date(), at.hour, at.minute);
}
```

`unix_seconds` counts from 1970-01-01 00:00:00 UTC; `utc_offset_seconds` is local time less
UTC. `DateTime` has the year, month, day, hour, minute, second and weekday (0 for Monday), and
`iso_date()` is what a `{name:date}` argument of a localised string takes ([UI](ui.md)). Both
languages work a date out with the same whole-number arithmetic and give the same one.

The clock is for people, not for the simulation:

- every read in a frame gets the same answer;
- a run that takes no real time (a headless simulation, a parity run, a test: anything with a
  fixed step) is given a clock that starts at 2000-01-01 00:00:00 UTC and counts on by the
  time the run has run, so two runs say the same; `simulated` is then true;
- a replay answers what the clock answered while its recording was made (input recording
  format 7, written only for a game that read the clock);
- two machines in a network session read two clocks, so nothing that must agree between them
  may depend on it.

## Navigation

A scene with an `environment.navigation` section has a navigation mesh for each agent type it
names (ABI 1.18; see [Navigation](navigation.md)).

| Rust | C++ | |
|---|---|---|
| `ctx.nav_agent("hollow")` | `nav_agent("hollow")` | An agent type by name, once |
| `ctx.nav_path(agent, from, to)` | `nav_path(agent, from, to)` | A `NavPath`: corners, the links they take, `partial` when the goal is cut off |
| `ctx.nav_nearest(agent, p, extents)` / `ctx.nav_height(agent, p)` | `nav_nearest(agent, p, extents)` / `nav_height(agent, p)` | The nearest point on the mesh, the floor's height |
| `ctx.nav_random_point(agent, centre, radius, seed)` | `nav_random_point(agent, centre, radius, seed)` | Reachable, and the same for the same seed |
| `ctx.nav_raycast(agent, from, to)` | `nav_raycast(agent, from, to)` | The wall a walk along the floor meets |
| `ctx.nav_area("water")` / `ctx.nav_set_area_cost(agent, area, Some(4.0))` | `nav_area("water")` / `nav_set_area_cost(agent, area, 4.0f)` | Costs per agent; no cost keeps it out |
| `ctx.nav_set_link_enabled(e, false)` | `nav_set_link_enabled(e, false)` | A `nav_link` switched off (a lift that has left) |
| `ctx.nav_link(e)` | `nav_link(e)` | A `nav_link`'s two ends in the world, its kind and whether it is switched on and joined (`NavLinkInfo`, ABI 1.53) |
| `ctx.nav_rebuild(min, max)` | `nav_rebuild(min, max)` | Rebuild a box after a gate opens, before the next frame |
| `ctx.nav_version()` / `ctx.nav_path_stale(agent, &path)` | `nav_version()` / `nav_path_stale(agent, path)` | Whether a path crossed a rebuilt tile |

## Physics

| Rust | C++ |
|---|---|
| `ctx.velocity(e)` / `ctx.set_velocity(e, v)` | `velocity(e)` / `set_velocity(e, v)` |
| `ctx.angular_velocity(e)` / `ctx.set_angular_velocity(e, w)` | `angular_velocity(e)` / `set_angular_velocity(e, w)` |
| `ctx.apply_impulse(e, impulse)`, `apply_impulse_at_point(e, impulse, point)`, `apply_torque_impulse(e, impulse)` | same names |
| `ctx.add_force(e, force)`, `add_force_at_point(e, force, point)`, `add_torque(e, torque)` | same names (call every fixed tick) |
| `ctx.move_character(desired, dt)` | `move_character(desired, dt)` |
| `ctx.resize_character(half_height)` (ABI 1.26) | `resize_character(half_height)` |
| `ctx.raycast(origin, dir, max, exclude)` | `raycast(origin, dir, max, exclude)` |
| `ctx.layer_mask(&["enemy", "default"])` | `layer_mask({"enemy", "default"})` |
| `ctx.raycast_layers(origin, dir, max, exclude, mask)` | `raycast_layers(origin, dir, max, exclude, mask)` |
| `ctx.overlaps()` / `ctx.overlaps_layers(mask)` / `ctx.overlaps_of(e, mask)` | `overlaps()` / `overlaps_layers(mask)` / `overlaps_of(e, mask)` |
| `ctx.overlap_sphere(center, radius, mask)` / `ctx.overlap_box(center, half, rotation, mask)` / `ctx.overlap_capsule(center, half_height, radius, rotation, mask)` (ABI 1.26) | `overlap_sphere(center, radius)` / `overlap_box(...)` / `overlap_capsule(...)` |
| `ctx.shape_cast(Shape::Ball { radius }, pos, rot, dir, max, exclude, mask)` | `shape_cast(ackee::Shape::ball(radius), pos, rot, dir, max, exclude, mask)` |
| `ctx.joint_position(e, JointAxis::AngularX)` | `joint_position(e, ackee::JointAxis::AngularX)` |
| `ctx.set_joint_motor_target(e, axis, position, velocity)` | `set_joint_motor_target(e, axis, position, velocity)` |
| `ctx.ragdoll_set_mode(e, RagdollMode::Dynamic, blend)` | `ragdoll_set_mode(e, ackee::RagdollMode::Dynamic, blend)` |
| `ctx.ragdoll_state(e)`, `ragdoll_bone_index(e, "head")`, `ragdoll_bone_transform(e, bone)` | same names |
| `ctx.ragdoll_apply_impulse(e, bone, impulse, point)`, `ragdoll_set_strength(e, s, balance)`, `ragdoll_get_up(e, seconds)` | same names |
| `ctx.raycast_bone(origin, dir, max, exclude, mask)` | `raycast_bone(origin, dir, max, exclude, mask)` |

See [Physics](physics.md) and [Ragdolls](ragdolls.md).

## Networking

| Rust | C++ | |
|---|---|---|
| `ctx.net_mode()` / `ctx.net_is_server()` | `net_mode()` / `net_is_server()` | Standalone, dedicated server, listen server or client |
| `ctx.net_local_client()` | `net_local_client()` | This client's id, once joined |
| `ctx.net_has_authority(e)` / `ctx.net_is_locally_controlled(e)` | `net_has_authority(e)` / `net_is_locally_controlled(e)` | Whether this machine decides, and whether its player controls |
| `ctx.net_owner(e)` / `ctx.net_set_owner(e, NetOwner::Client(id))` | `net_owner(e)` / `net_set_owner(e, id)` | Who owns a replicated entity; hand it over (server only) |
| `ctx.net_spawn(prefab, position, owner)` | `net_spawn(prefab, position, owner)` | Spawn a networked prefab (server only) |
| `self.rpc_fire(ctx, dir)` | `rpc(&Player::fire, dir)` | Call this component's RPC where its flags say |
| `ctx.net_call_rpc(e, "Player", "fire", &[...])` | `net_call_rpc(e, "Player", "fire", ...)` | Call any component's RPC by name |
| `fn on_rep_notify(&mut self, ctx, field: &str)` | `void on_rep_notify(std::string_view field) override` | A `notify` property changed from the server (client) |
| `fn on_client_connected(&mut self, ctx, client: u32)` | `void on_client_connected(std::uint32_t client_id) override` | Also `on_client_disconnected` (server) |

See [Networking](networking.md).

## Terrain

| Rust | C++ | |
|---|---|---|
| `ctx.terrain_height_at(x, z)` | `terrain_height_at(x, z)` | World height of the ground under world X and Z (`Option<f32>` / `std::optional<float>`) |
| `ctx.terrain_normal_at(x, z)` | `terrain_normal_at(x, z)` | The ground's upward normal |
| `ctx.terrain_layer_at(x, z)` | `terrain_layer_at(x, z)` | The splat layer painted most there: `index` and `name` |

They answer nothing off the terrain, over holes, or where a tile hasn't streamed in. See
[Terrain](terrain.md).

## Characters

| Rust | C++ | |
|---|---|---|
| `ctx.set_animation_parameter(e, "Speed", 3.2f32)` | `set_animation_parameter(e, "Speed", 3.2f)` | One parameter of the entity's animation graph. Takes `f32`, `bool`, `i32`, `Vec2`, `Vec3` or text (ABI 1.14) |
| `ctx.animation_parameter(e, "Speed")` | `animation_parameter(e, "Speed")` | Reads one back as an `AnimationParameter`: `as_f32()`, `as_bool()`, `as_str()` and so on |
| `ctx.play_animation_graph(e, path)` | `play_animation_graph(e, path)` | Swaps the graph, keeping the clips; parameters start at the new graph's defaults |
| `ctx.animation_state(e, "Locomotion")` | `animation_state(e, "Locomotion")` | The state a machine is in, once a tick has reached it |
| `ctx.animation_events(e)` | `animation_events(e)` | The clip events the entity's graph fired in its most recent evaluation, each an `AnimationEvent { clip, name }` |
| `ctx.animation_event_fired(e, "Footstep")` | `animation_event_fired(e, "Footstep")` | Whether one of them has that name — the short way to ask |
| `ctx.ik_target(e, "RightHand", position, rotation, weight)` | `ik_target(e, "RightHand", position, rotation, weight)` | Points a chain at a world-space position; the rotation is optional |
| `ctx.clear_ik_target(e, chain)` | `clear_ik_target(e, chain)` | Gives the chain back to the animation |
| `ctx.ik_target_socket(e, chain, other, "Grip", weight)` | `ik_target_socket(e, chain, other, "Grip", weight)` | A hand on another character's socket, resolved every step |
| `ctx.look_at(e, "Head", target, weight)` / `ctx.clear_look_at(e, "Head")` | `look_at(...)` / `clear_look_at(...)` | A look-at chain, within its own limits |
| `ctx.set_foot_placement(e, true)` | `set_foot_placement(e, true)` | The feet follow the ground under them |
| `ctx.set_foot_features(e, "left_leg", FootFeatures::LOCK, true)` | `set_foot_features(e, "left_leg", ackee::FootFeatures::lock(), true)` | Foot locking, toe roll and stride warping, for one foot or (an empty name) every foot (ABI 1.24); see [Rigs and IK](rigs-and-ik.md#feet-that-stay-put) |
| `ctx.foot_state(e, "left_leg")` | `foot_state(e, "left_leg")` | Whether the foot is pinned and where, how far it rolled onto its ball, its stride ratio and its features (ABI 1.24) |
| `ctx.socket_transform(e, "Grip")` | `socket_transform(e, "Grip")` | A socket's world position and rotation, after everything that changes the pose |
| `ctx.set_morph_weight(e, name, w)` / `ctx.morph_weight(e, name)` | `set_morph_weight(e, name, w)` / `morph_weight(e, name)` | A blendshape by target name; a negative weight releases it |
| `ctx.set_face_weight(e, "jawOpen", 0.8)` | `set_face_weight(e, "jawOpen", 0.8)` | One of the fifty-two ARKit shapes, over whatever is playing |
| `ctx.play_face_performance(e, path, looping)` / `ctx.stop_face(e)` | `play_face_performance(...)` / `stop_face(e)` | A `*.facecap.ron` on the face; stopping falls back to blinking |
| `ctx.set_character_variant(e, "Winter")` | `set_character_variant(e, "Winter")` | Wears one of the model's material variants |
| `ctx.set_wind(Vec3::new(-0.5, 0.0, 2.2))` / `ctx.wind()` | `set_wind({-0.5f, 0.0f, 2.2f})` / `wind()` | The wind every groom and every garment feels, in metres a second, world space |

The wind takes no entity because there is only one of it: it is weather, not a force on a body.
A scene's `environment.wind` says what it starts at, and a fan, a storm or a passing lorry is
gameplay moving that one number; a game that wants wind falling off with distance works the
falloff out itself and sets what the character in shot should feel. It takes effect on the next
fixed tick, and a vector that is not finite is refused rather than passed to every particle in
the world. See [Hair and cloth](hair-and-cloth.md#wind).

Everything here is simulation, so a `--simulate` run does what a windowed one does.
`set_character_variant` included: which outfit a character has on is recorded on the character
either way, and the name is checked against the model's own variants either way; a run that is
drawing rebuilds the entity's materials as well. So is the wind: hair and cloth are stepped on
the fixed tick whether or not anything is drawing, so a headless run feels the same wind and
hashes the same strands.

A blendshape held by name goes on the face's manual layer where the target is one of the ARKit
shapes and the entity has a face, so it holds over a clip and over a performance; any other
target is written straight into the entity's weights, where the next clip- or face-driven write
to that same target replaces it. Nothing else drives a body slider, so a body slider holds.

A clip's named moments — a footstep, the frame a sword connects — are **polled** rather than
delivered to a callback, so that every language and every run sees the same ones in the same
order. `animation_events(e)` is what the entity's graph fired during its most recent evaluation,
and the list stands until that graph is evaluated again — one fixed step — however many components
read it. Gameplay's fixed tick runs before the animation graphs of the same step, so
`on_fixed_tick` sees the step before's events and `on_tick` those of the frame's last fixed step;
either way each is offered exactly once. See [Clip events](animation-graphs.md#clip-events).

## Sound, sprites, particles, animation and UI

| Rust | C++ |
|---|---|
| `ctx.play_sound("sounds/jump.wav", volume)` | `play_sound("sounds/jump.wav", volume)` |
| `ctx.set_bus_reverb(Bus::Sfx, Reverb::CAVERN, 0.5)` / `ctx.clear_bus_reverb(Bus::Sfx, 0.5)` (ABI 1.19) | `set_bus_reverb(ackee::Bus::Sfx, ackee::Reverb::cavern(), 0.5f)` / `clear_bus_reverb(...)` |
| `ctx.set_bus_volume(Bus::Music, 0.3)` / `ctx.bus_volume(Bus::Music)` (ABI 1.26; kept in the player's settings) | `set_bus_volume(ackee::Bus::Music, 0.3f)` / `bus_volume(ackee::Bus::Music)` |
| `ctx.find_bus("dialogue")` / `ctx.set_bus_filter(bus, 800.0, 0.0, 0.5)` / `ctx.blend_snapshot("underwater", 1.0, 0.5)` (ABI 1.27) | `find_bus("dialogue")` / `set_bus_filter(bus, 800.0f, 0.0f, 0.5f)` / `blend_snapshot("underwater", 1.0f, 0.5f)` |
| `ctx.play_container("sounds/steps.sound.ron", 1.0)` / `ctx.play_container_at(path, position, 1.0)` / `ctx.set_sound_filter(sound, 900.0, 0.0, 0.25)` (ABI 1.27) | `play_container("sounds/steps.sound.ron")` / `play_container_at(path, position)` / `set_sound_filter(sound, 900.0f, 0.0f)` |
| `ctx.play_music("music/boss.music.ron", Quantize::Bar, 1.5)` / `ctx.music_stinger(path, Quantize::Beat, 1.0)` / `ctx.set_music_intensity(0.8, 2.0)` / `ctx.stop_music(Quantize::Bar, 3.0)` (ABI 1.27) | `play_music(path, ackee::Quantize::Bar, 1.5f)` / `music_stinger(path)` / `set_music_intensity(0.8f, 2.0f)` / `stop_music()` |
| `ctx.play_sequence("cutscenes/intro.sequence.ron")` / `ctx.sequence_time(handle)` / `ctx.stop_sequence(handle)` (ABI 1.28) | `play_sequence("cutscenes/intro.sequence.ron")` / `sequence_time(handle)` / `stop_sequence(handle)` |
| `ctx.play_property_clip(door, "clips/door.propclip.ron")` / `ctx.stop_property_clip(door)` (ABI 1.28) | `play_property_clip(door, "clips/door.propclip.ron")` / `stop_property_clip(door)` |
| `ctx.play_montage(me, "UpperBody", "montages/punch.montage.ron", None)` / `ctx.montage_state(me, id)` / `ctx.jump_montage(me, "UpperBody", "Finish")` / `ctx.stop_montage(me, "UpperBody", 0.2)` (ABI 1.28) | `play_montage(me, "UpperBody", "montages/punch.montage.ron")` / `montage_state(me, id)` / `jump_montage(me, "UpperBody", "Finish")` / `stop_montage(me, "UpperBody")` |
| `ctx.add_scene("levels/town.ron")` / `ctx.added_scene(handle)` / `ctx.remove_scene(handle)` (ABI 1.29) | `add_scene("levels/town.ron")` / `added_scene(handle)` / `remove_scene(handle)` |
| `ctx.change_scene("levels/next.ron")` / `ctx.scene_change_progress()` (ABI 1.29) | `change_scene("levels/next.ron")` / `scene_change_progress()` |
| `ctx.unlock_achievement("first_kill")` / `ctx.set_stat("kills", 7.0)` / `ctx.submit_score("score", 4210)` / `ctx.set_presence("status", "Cargo Bay")` (ABI 1.30) | same names |
| `ctx.create_lobby(4, true)` / `ctx.join_lobby(id)` / `ctx.host_over_relay()` / `ctx.join_over_relay()` (ABI 1.30) | same names |
| `ctx.test_fail("...")` / `ctx.check(ok, "...")` / `ctx.test_pass()` in a `#[ackee::test]` component (ABI 1.30) | the same in an `ACKEE_TEST` component |
| `ctx.blackboard_float(me, "alarm")` / `ctx.set_blackboard_entity(me, "target", Some(e))` / `ctx.blackboard_is_set(me, "target")` (ABI 1.31) | `blackboard_float(me, "alarm")` (an `std::optional`), the same names |
| `ctx.start_behaviour(me, "ai/hound.behaviour.ron")` / `ctx.behaviour_task(me)` / `ctx.finish_behaviour_task(me, "bite", true)` (ABI 1.31) | same names |
| `ctx.report_noise(at, 14.0, Some(me))` / `ctx.report_damage(victim, Some(me), 25.0)` / `ctx.perception_target(me)` / `ctx.env_query(me, "ai/cover.query.ron")` (ABI 1.31) | same names |
| `ctx.set_vehicle_input(me, VehicleInput { throttle, brake, steer, handbrake })` / `ctx.vehicle_state(me)` / `ctx.vehicle_wheel(me, 0)` (ABI 1.32) | same names (`vehicle_state` an `std::optional`) |
| `ctx.play_sprite(e, "Run")`, `set_sprite_frame`, `set_sprite_color`, `set_sprite_flip` | same names |
| `ctx.burst_particles(e, count)`, `set_particles_emitting(e, on)` | same names |
| `ctx.play_animation(e, "Walk", blend_seconds, looping)`, `set_animation_speed`, `animation_time` | same names |
| `ctx.play_sound_at(path, position, volume, Spatial::default())`, `attach_sound(sound, e)` (ABI 1.22) | `play_sound_at(path, position, volume, ackee::Spatial{})`, `attach_sound(sound, e)` |
| `ctx.ui_text(...)`, `ui_rect(...)`, `ui_image(...)`, `ui_screen_size()` | same names |
| `ctx.ui_font(path)`, `ui_text_box(font, position, size, max_width, text, color, align)`, `ui_measure_text(font, size, text, max_width)`, `ui_set_clip(Some(rect))` (ABI 1.22) | same names; `ui_set_clip(std::nullopt)` ends a clip |
| `ctx.input_text()`, `set_text_capture(on)`, `key_label(Key::W)` (ABI 1.22) | same names |
| `ctx.debug_line(from, to, color, on_top)`, `debug_box`, `debug_circle`, `debug_sphere`, `debug_capsule`, `debug_arrow` (ABI 1.22) | same names |
| `ackee::ease::cubic_out(t)`, `Ease::BounceOut.apply(t)`, `ease::lerp(a, b, t)` | `ackee::ease::cubic_out(t)`, `ackee::ease::apply(ackee::Ease::BounceOut, t)`, `ackee::ease::lerp(a, b, t)` |
| `let _scope = ctx.profile("name");` | `const auto scope = profile("name");` |

The easing curves are the polynomial and piecewise ones — quadratic to quintic, smoothstep and
smootherstep, back and bounce — written with the same operations in both SDKs, so an eased value
is the same bits in Rust and C++ (sine, exponential and elastic curves would depend on each
language's maths library and are left out). The graph's `Tween` node has an `Ease` pin with the
same curves, linear by default.

See [Audio](audio.md), [2D games and sprites](sprites.md), [Particles](particles.md),
[Skeletal animation](animation.md), [In-game UI](ui.md), [Input](input.md) and
[Profiling](profiling.md).

## Logging

Rust: `ctx.info(...)`, `ctx.warn(...)`, `ctx.log(level, ...)`.
C++: `ackee::log_info("{}", value)` and friends, with `std::format` syntax.

Log output goes to the terminal and to the editor's console.
