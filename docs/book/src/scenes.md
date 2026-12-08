# Scenes and prefabs

Scenes and prefabs are [RON](https://github.com/ron-rs/ron) files. They are easy to read, diff
and merge, and the editor writes them in the same format.

## A scene

```ron
(
    environment: (exposure: 1.0, gravity: (0.0, -9.81, 0.0), seed: 7),
    globals: { "score": 0.0 },
    entities: [
        (
            name: Some("Player"),
            transform: (translation: (0.0, 1.0, 8.0)),
            mesh: Some(Gltf("models/robot.gltf")),
            animator: Some((clip: Some("Idle"))),
            collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
            character_controller: Some(()),
            components: [(type: "PlayerController", properties: { "speed": 5.0 })],
        ),
        (prefab: Some("prefabs/pickup.ron"), transform: (translation: (0.0, 0.8, 3.0))),
    ],
)
```

**Asset paths** (models, textures, prefabs, sounds) are relative to the scene's directory, the
game's *asset directory*. Keep everything the game loads inside it: that directory is what
[cooking](packaging.md) turns into a content pack.

## Environment

| Field | Default | Meaning |
|---|---|---|
| `skybox` | none | An equirectangular `.hdr` or `.exr` image, or a `*.sky.ron` [sky](skies.md): the sky, and the light it gives ([Rendering](rendering.md#an-hdr-image)) |
| `sky_intensity` | `1.0` | Brightness multiplier for the sky and its light |
| `exposure` | `1.0` | Brightness multiplier before tonemapping |
| `bloom_threshold` | `1.0` | HDR brightness where bloom starts |
| `bloom_intensity` | `0.35` | Strength of the bloom |
| `tonemapping` | `true` | ACES tonemapping; `false` keeps exact colors (useful for 2D) |
| `ambient_occlusion` | none | `Some((radius: 0.5, intensity: 1.0))` darkens creases and contact areas ([Rendering](rendering.md#ambient-occlusion-and-anti-aliasing)) |
| `anti_aliasing` | `None` | `Fxaa` or `Taa` smooth jagged edges; `Fsr` and `Dlss` upscale instead of TAA ([Rendering](rendering.md#ambient-occlusion-and-anti-aliasing), [Upscaling](upscaling.md)) |
| `dynamic_gi` | `false` | Indirect light that follows the scene as it changes ([Rendering](rendering.md#turning-it-on)). Ignored on WebGL2-class GPUs |
| `reflections` | `false` | Smooth surfaces mirror what is on the screen ([Rendering](rendering.md#reflections)). Ignored on WebGL2-class GPUs |
| `exposure_mode` | none | `Physical` meters from the camera's lens, `Auto((min_ev: -2.0, max_ev: 16.0))` from the frame ([Rendering](rendering.md#exposure)) |
| `grading` | neutral | The tonemapper, the colour grade and the film effects ([Rendering](rendering.md#the-exposure-the-curve-and-the-grade)) |
| `depth_of_field` | none | `Some((max_radius: 18.0))`; the camera's `focus_distance` is where the focus plane is ([Rendering](rendering.md#depth-of-field-and-motion-blur)) |
| `motion_blur` | none | `Some((shutter: 0.5))` ([Rendering](rendering.md#depth-of-field-and-motion-blur)) |
| `shadows` | `(distance: 80.0)` | How far the main light casts, and whether its shadows are soft and have contact ([Rendering](rendering.md#softer-and-in-contact)) |
| `fog` | none | `(density: 0.02, albedo: (1.0, 1.0, 1.0))`; density 0 is no fog ([Rendering](rendering.md#fog)) |
| `toon` | none | `Some((bands: 3, shadow_tint: (0.55, 0.6, 0.8)))`: cel shading of every lit material, soft-edged bands, a rim and one hard highlight; a material opts out with `toon: Some(false)` ([Rendering](rendering.md#toon-shading-and-outlines)) |
| `outline` | none | `Some((thickness: 1.6, color: (0.09, 0.07, 0.08)))`: ink on silhouettes and creases, fading out by `fade_end` metres and into the fog ([Rendering](rendering.md#the-ink)) |
| `virtual_geometry` | defaults | Cluster error and page budget ([GPU-driven rendering](gpu-driven.md)) |
| `parameters` | none | Named `vec4`s materials multiply by ([Rendering](rendering.md#global-material-parameters)) |
| `gravity` | `(0.0, -9.81, 0.0)` | Physics gravity |
| `seed` | `1` | Seed of the gameplay random generator |

The environment also holds `image_sky_weight` and `star_catalogue` ([Skies](skies.md)),
`upscaler_quality` and `sharpness` ([Upscaling](upscaling.md)), `weather` and
`volumetric_clouds` ([Weather](weather.md)), `hair`, `cloth` and `wind` ([Hair and cloth](hair-and-cloth.md)),
`navigation` ([Navigation](navigation.md)), `floating_origin` ([Large worlds](large-worlds.md)),
`physics_2d` and `ambient_2d` ([2D](two-d.md)), `post_effects`
([Rendering extras](rendering-extras.md)) and `rules` ([Gameplay frameworks](gameplay-frameworks.md)).

An entity can also carry `reflection_probe: Some((size: (10.0, 6.0, 10.0), blend: 1.0))`: smooth surfaces in that box reflect the room around the probe rather than the sky ([Rendering](rendering.md#reflection-probes)). And `planar_reflection: Some((half_size: (30.0, 30.0)))` makes its local XZ plane a mirror that shows the scene itself: a lake, a polished floor, a mirror on a wall ([Rendering](rendering.md#planar-reflections)).

Every one of these can be overridden inside a box or a sphere by a [render volume](rendering.md#volumes-and-profiles), which is how a scene changes its look when the camera walks indoors.

## Globals

`globals` is a map of named numbers any component can read and write (`global("score")`,
`set_global("score", 10.0)`). Save games keep them.

## Resources

`resources` sets the values a scene starts the modules' resources at, by resource, then field
([Data and systems](data-and-systems.md#resources)). Fields it does not name keep the module's
defaults. A resource is named in full (`"swarm_rust.Flock"`) or, if only one module declares it,
by its short name:

```ron
resources: {
    "Flock": { "cohesion": 0.4, "max_speed": 7.0 },
},
```

Save games keep every resource's current value.

## Sub-levels

`sub_levels` names other scene files that are parts of this one
([Streaming worlds](streaming.md#sub-levels)).

## Entity fields

Every field is optional.

| Field | Chapter |
|---|---|
| `id` | Stable id that entity properties refer to; unique in the scene (the editor assigns them) |
| `name` | Lets components find the entity (`find_entity("Player")`) |
| `prefab` | Instantiates a prefab; the other fields override it |
| `transform` | `translation`, `rotation` (Euler degrees: pitch, yaw, roll), `scale`, `look_at` |
| `mesh`, `material` | [3D rendering](rendering.md) |
| `camera`, `directional_light`, `point_light`, `spot_light` | [3D rendering](rendering.md) |
| `rect_light`, `disc_light` | [Area lights](rendering.md#area-lights) |
| `sky_atmosphere` | [A computed sky](rendering.md#a-computed-one) |
| `render_volume` | [Volumes and profiles](rendering.md#volumes-and-profiles) |
| `fog_volume` | [Fog volumes](rendering.md#fog-volumes) |
| `decal` | [Decals](rendering.md#decals) |
| `light_probes` | [Baked lighting](rendering.md#baked-lighting) |
| `camera_2d`, `sprite` | [2D games and sprites](sprites.md) |
| `particles` | [Particles](particles.md) |
| `animator` | [Skeletal animation](animation.md) |
| `replicated` | [Networking](networking.md) |
| `rigid_body`, `collider`, `joint`, `character_controller` | [Physics](physics.md) |
| `ragdoll` | [Ragdolls](ragdolls.md) |
| `terrain`, `streaming_source` | [Terrain](terrain.md) |
| `reflection_probe`, `planar_reflection` | [Reflection probes](rendering.md#reflection-probes), [Planar reflections](rendering.md#planar-reflections) |
| `room`, `portal` | [Rooms and portals](rendering.md#rooms-and-portals) |
| `effect`, `trail` | [Particles](particles.md) |
| `property_animation`, `cine_camera` | [Sequences](sequences.md) |
| `character`, `socket`, `hair`, `cloth` | [Characters](characters.md), [Hair and cloth](hair-and-cloth.md) |
| `nav_link`, `nav_area` | [Navigation](navigation.md) |
| `reverb_zone` | [Audio](audio.md) |
| `streaming_volume` | [Streaming](streaming.md) |
| `blackboard`, `behaviour`, `perception`, `perceivable`, `state_machine` | [Behaviour](behaviour.md) |
| `vehicle` | [Vehicles](vehicles.md) |
| `water_body`, `buoyancy`, `swimmer` | [Water](water.md) |
| `wind_zone` | [Weather](weather.md) |
| `weather_volume`, `storm_cell`, `wind_motor` | [Weather over the world](weather-map.md) |
| `tags`, `attributes`, `smart_object`, `abilities`, `camera_rig`, `pawn` | [Gameplay frameworks](gameplay-frameworks.md) |
| `tilemap`, `physics_2d`, `light_2d`, `skeleton_2d` | [2D](two-d.md) |
| `world_canvas` | [In-game UI](ui.md) |
| `destructible`, `soft_body` | [Destruction and soft bodies](destruction.md) |
| `lens_flare`, `vat_crowd`, `impostor` | [Rendering extras](rendering-extras.md) |
| `blockout`, `spline`, `vertex_paint` | [Level design](level-design.md) |
| `procedural` | [Point graphs](point-graphs.md) |
| `world_partition`, `grid_layer`, `data_layer`, `painted_foliage`, `foliage_volume` | [Long views](far-field.md) |
| `components` | Gameplay components: `(type: "Name", properties: { "field": value })` |
| `children` | Child entities, whose transforms are relative to this one |

Property values are numbers, booleans, text, lists and maps; entity references are the target's
`id`. See [Properties, functions and events](reflection.md#scenes).

## Children

Nest entities to move them together. A child's `transform` is relative to its parent:

```ron
(
    name: Some("Cart"),
    transform: (translation: (10.0, 0.0, 0.0)),
    children: [
        (name: Some("Wheel"), mesh: Some(Sphere), transform: (translation: (1.0, -0.5, 0.0))),
        (name: Some("Seat"), prefab: Some("prefabs/seat.ron"), transform: (translation: (0.0, 1.0, 0.0))),
    ],
)
```

Children can have prefabs and children of their own. A prefab's children come first, followed by
any the instance adds. Physics bodies on children simulate in world space. Despawning an entity
despawns its children, and saves keep the hierarchy.

## Prefabs

A prefab is a single entity in its own file:

```ron
// prefabs/pickup.ron
(
    name: Some("Pickup"),
    mesh: Some(Sphere),
    material: Some((asset: Some("materials/gold.material.ron"))),
    transform: (scale: (0.6, 0.6, 0.6)),
    rigid_body: Some((kind: Kinematic)),
    collider: Some((shape: Ball(radius: 0.45), sensor: true)),
    components: [(type: "Pickup")],
)
```

An instance's fields win over the prefab's. Its transform places the prefab (scales multiply),
component properties are merged by component type, and its children are added after the prefab's.
Prefabs can include other prefabs. The instance's `id` is its own; entities the prefab defines get
ids when spawned, so scene properties can't refer to them.

Spawn prefabs at runtime with `spawn_prefab("prefabs/pickup.ron", transform)`. The first spawn of
a prefab decodes its models and textures in that frame; a big one (a boss) is better
[preloaded](gameplay-api.md#pausing-slow-motion-and-preloading) with `preload` in a countdown or a
loading screen, which does that decoding on the engine's I/O workers ahead of time.

A prefab can be made from an entity already in a scene: **Make Prefab** in the editor's
hierarchy (right-click), or the `scene.make_prefab` tool of the [MCP server](reference/mcp-tools.md),
writes the entity with its children, at the origin and without ids, and makes the entity an
instance of the new file.

## Saving and loading

`save_game("slot")` and `load_game("slot")` snapshot the whole scene: every entity with its id,
component properties and data components (including entity references), velocities, globals and
module resources. Save files are scenes too, written to the game's save
directory (`saves/` next to the scene during development; a per-user directory for a
[packaged game](packaging.md)).
