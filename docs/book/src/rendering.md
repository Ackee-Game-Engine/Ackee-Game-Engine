# 3D rendering

The renderer uses [wgpu](https://wgpu.rs), running on DirectX 12, Vulkan or Metal. Each frame blends
the [volumes](#volumes-and-profiles) the camera is in into one set of settings, culls the scene,
sorts point and spot lights into clusters, renders shadow maps, builds the sky's tables and the
fog's froxels, optionally a depth and motion pre-pass with ambient occlusion, then the scene
into an HDR target, then TAA, motion blur, depth of field, bloom, the exposure, the tonemapper,
the grade and FXAA, and finally the [UI](ui.md).

This chapter goes roughly in that order: what you put in a scene, then what the camera does with
it, then what happens to the light on the way out.

## Meshes

```ron
mesh: Some(Cube),                               // side 1
mesh: Some(Sphere),                             // radius 0.5
mesh: Some(Plane(uv_repeat: 10.0)),             // side 1, in the XZ plane
mesh: Some(Capsule(radius: 0.4, half_height: 0.5)),
mesh: Some(Gltf("models/robot.gltf")),          // .gltf or .glb
```

glTF files bring their own materials (factors, texture maps, alpha mode and double-sidedness),
tangents and a second UV set. When a file has no tangents, the importer generates
them with MikkTSpace, as the glTF specification asks. Skinned glTF models animate; see
[Skeletal animation](animation.md).

### Levels of detail

A model can carry coarser versions of itself and switch between them by how big it is on the
screen. Put them in a file of the model's own name with `.model.ron` added, beside it, so every scene
that names the model gets them:

```ron
// models/statue.gltf.model.ron
(
    lods: [
        (screen_size: 0.25),                          // no file: the model itself
        (model: Some("models/statue_mid.gltf"), screen_size: 0.10),
        (model: Some("models/statue_low.gltf"), screen_size: 0.0),
    ],
    lod_fade: 0.15,
)
```

`screen_size` is the fraction of the screen's height the model's bounding sphere covers, at or
above which that level is used; levels go finest first, so it falls down the list, and the last
one should be `0.0` or the model disappears in the distance. Levels a source file carries by name
(`_LOD1` onwards) are written into the list by [importing](importing.md) it.

`lod_fade` is how wide the crossover is, as a fraction of the threshold. Inside it both levels
draw at once, each with half the pixels of a dither pattern and each with the *other* half, so
the two together are a whole surface and TAA resolves the change over a few frames of walking
rather than in one pop. Set it to `0.0` for a hard switch.

Virtual geometry ([GPU-driven rendering](gpu-driven.md)) needs none of this — choosing the cut
through its cluster DAG *is* the level of detail — so a model that is both keeps the DAG and
ignores the list.

**A model of several materials.** A level replaces the model's *first* primitive and wears the
model's material; a tree of bark and leaves would keep its leaves at full detail at every
distance. Two settings make a level the whole model
([ADR 0072](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0072-levels-of-detail-that-are-whole-models-and-shared-textures.md)):

```ron
// models/birch.glb.model.ron
(
    lods: [
        (screen_size: 0.3),
        (model: Some("models/birch_lod1.glb"), screen_size: 0.12),
        (model: Some("models/birch_lod2.glb"), screen_size: 0.04),
        // The far shell: one primitive, drawn opaque in a material of its own.
        (model: Some("models/birch_lod3.glb"), screen_size: 0.0,
         material: Some("materials/birch_shell.material.ron")),
    ],
    lod_primitives: true,
)
```

With `lod_primitives: true` every level's glTF is the whole model — the bark and the leaves, each
primitive wearing its own material — and each level draws its own; a level that merged them into
one shell draws just that. A level's `material` dresses its mesh in a material file of its own,
which is how a far level of alpha-tested leaves becomes an opaque shell drawn through the opaque
pipeline. A character's file takes `lod_primitives: true` too, for the levels it lists: each
level's further primitives are dressed by the character's `materials` as the model's are. Without
the flag nothing changes: the further primitives draw at every level, as they always did.

Levels exported from one source usually carry the same textures, and so do kit pieces exported
with one atlas. A model's images are shared by what they hold: two files carrying the same
picture get one GPU texture between them, so a level costs its triangles and not another copy of
its textures.

### Switching things off

The GPU culls what the camera cannot see, but the CPU builds the frame's draw lists, each shadow
view's casters and the object buffer from every mesh in the world first. Where a game knows that
a whole part of a level cannot be seen from where the player is — the other floors of a mine, the
inside of a building from the street — it switches that part off, and it costs nothing:

```rust
// Level 2's groups, while the player is on Level 1.
ctx.set_field(level_two, "Visibility", "visible", Value::Bool(false));
```

`Visibility.visible` is on every entity (one without the component reads `true`, and writing it
adds it) and takes the entity's descendants with it: meshes, skinned and virtual meshes, sprites,
hair, cloth, particles, local lights, terrains and their foliage — what an editor's hidden
entities leave out. Physics, navigation and sound are untouched. It is not occlusion culling: a
part switched off in view vanishes. A mine of stacked levels, for one, can switch
off those whose height band the eye is not in; [ADR
0062](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0062-a-visibility-switch.md)
has the measurements behind it.

To fade a part out rather than switch it off -- or to draw it tinted, as a ghost or a copy in
fog -- give it an `Appearance` instead: see [Tints, fades and ghosts](appearance.md).

### Rooms and portals

A building seen from inside it is mostly walls: whatever is in the other rooms is hidden, and the
GPU's occlusion culling finds that out only after the CPU has put every chair of every room in
the frame's lists. **Rooms and portals** let the renderer know it beforehand
([ADR 0064](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0064-rooms-and-portals.md)).
A `room` is a box -- the space inside an interior's walls -- and a `portal` is an opening
between two rooms or between a room and the outside: a doorway, a window, a stairwell, open or
shut.

```ron
(name: Some("Kitchen"), transform: (translation: (6.2, 1.5, 0.0)),
 room: Some((half_extents: (3.0, 1.5, 3.0)))),
(name: Some("Kitchen door"), transform: (translation: (3.1, 1.05, 0.0), rotation: (0.0, 90.0, 0.0)),
 portal: Some((size: (1.0, 2.1), open: false))),
```

- A room's box is `half_extents` about `offset`, in the entity's frame (its rotation turns it,
  its scale scales it). A room stops at the inner faces of its walls.
- A portal's opening is `size` wide and high in the entity's X and Y, facing along its Z. It
  joins the room its front looks into within a metre and the room behind it; a side with no
  room is **the outside**. Neither names the other, so rooms and portals can come from prefabs.
- Each frame the camera's room is found and the view is walked out through every open portal
  it can see, the view narrowed to each opening as it goes. What lies wholly inside rooms the
  walk did not reach is left out of the frame: meshes, skinned and virtual models, sprites,
  hair, cloth, particles, lights (and with them their shadow maps, their place in the light
  lists and their beams in the fog), decals, fog volumes and reflection probes.
- **The outside is always drawn**: the street, the terrain, the buildings' shells, the floors
  between storeys. So is anything that reaches out of the rooms into it, or into a room the walk
  reached. A camera outside every room starts from the outside and sees into the rooms whose
  windows and doors it can see.
- **Not culled:** the sun's shadows (a culled room's furniture still casts into the cascades,
  so sunlight through one window and out of another is right), the ray-traced scene and the
  voxel clipmap, which light and reflect what the camera cannot see.
- A light is culled by where it reaches, not by the room it hangs in: a lamp whose range goes
  through a wall into a room the camera can see stays. Keep ranges inside rooms and spot lights
  pointing into them, and a room out of sight costs nothing.

Gameplay opens and shuts a door by name, from either language:

```rust
ctx.set_field(door, "Portal", "open", Value::Bool(true));   // the room beyond is back next frame
```

`room_culling` switches the culling off and on (`ctx.set_graphics("room_culling", 0.0)`), and
`rooms_reached` reads how many rooms the last frame reached. A scene without rooms draws exactly
what it drew before. The editor draws the rooms and what the view reached (**Show > Rooms**);
`rooms.layout`, `rooms.visit` and `rooms.fit` do the same over MCP. What it saves is in
[`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md).

## Volumes and profiles

A scene's `environment` sets every scene-wide rendering setting: the exposure, the fog, the
grade, the shadow distance, all of it. That is the right shape for a scene that looks the same
everywhere, and no use at all for one that does not. Walking indoors should cost two stops and
thin the fog; standing under the colonnade on the way should cost neither.

A **profile** is a file of *overrides* — a `*.volume.ron` in which every field is optional:

```ron
// volumes/indoors.volume.ron
(
    exposure: Some(0.25),
    fog: Some((density: 0.004, height: 1.0, falloff: 0.4, albedo: (0.9, 0.9, 0.95))),
)
```

A field left out is not "off". It is silence: whatever the scene, or a lower-priority volume,
already said stays. That is the whole point of a profile, and it is why this one can thin the
fog without also asserting a tonemapper it has no opinion about.

A **volume** is an entity section that says where a profile applies:

```ron
(
    name: Some("Indoors"),
    transform: (translation: (0.0, 2.5, -11.0)),
    render_volume: Some((
        shape: Box(size: (22.0, 5.0, 6.0)),   // or Sphere(radius: 8.0), or Global
        blend: 1.5,                            // metres to fade in over, from the edge
        priority: 10,                          // higher wins where two overlap
        overrides: (exposure: Some(0.25)),     // or profile: Some("volumes/indoors.volume.ron")
    )),
),
```

Each frame, the volumes containing the camera are folded into the scene's `environment`, lowest
priority first, each weighted by how far inside its `blend` distance the camera is. `blend` is
what makes walking indoors happen over a stride rather than at a line on the floor.

Continuous settings blend. Settings with no halfway — a tonemapper, an exposure mode, an
anti-aliasing mode — switch when the weight passes half.

**A scene with no volumes renders exactly what it rendered before.** The `environment` section
*is* the default global profile, so nothing here changes a scene that does not ask for it.

In the editor, the Scene Settings panel shows the scene's `environment` at the top and, under it, what
the renderer is actually being given, with the volume that last moved each value named beside it
— which is the answer to "why is it dark in here". Volume bounds draw in the viewport.

Effects that are themselves off-or-on take three states rather than two, so a volume can turn
one *off* and not only configure it:

```ron
overrides: (
    ambient_occlusion: Some(Off),                          // off in here
    depth_of_field: Some(On((max_radius: 24.0))),          // on, with these settings
    // motion_blur left out entirely: no opinion, whatever the scene says
),
```

## Cameras

```ron
camera: Some((fov_degrees: 60.0, near: 0.1, far: 500.0, clear_color: (0.36, 0.52, 0.72, 1.0))),
```

The first entity with a camera renders the scene. Place it with the transform (`look_at` is
handy) and move it from gameplay code, like the demo's `CameraFollow`.

### A physical camera

Add a `physical` section and the camera stops being a field of view and becomes a lens and a
sensor:

```ron
camera: Some((
    near: 0.1,
    far: 240.0,
    physical: Some((
        aperture: 2.0,            // the f-stop
        shutter: 0.008,           // seconds
        iso: 200.0,
        focal_length: 35.0,       // millimetres
        sensor_height: 24.0,      // millimetres; 24 is full frame
        focus_distance: 14.0,     // metres
        exposure_compensation: 0.0,  // stops; positive opens up
    )),
)),
```

**With a `physical` section, `fov_degrees` is ignored.** A 35 mm lens on a full-frame sensor
already says what the field of view is, and two sources for one number is two sources that
disagree. The editor's camera inspector prints what the lens and sensor come to — the vertical
angle, and the exposure value of the aperture and shutter — under the numbers that set them.

The lens is what [depth of field](#post-processing) blurs away from, and the shutter is what
[motion blur](#post-processing) smears along.

### Exposure

Three ways to decide how much light reaches the image, set in the `environment` (or overridden
by a volume):

```ron
environment: (exposure: 1.0),                       // Manual: a multiplier
environment: (exposure_mode: Some(Physical)),       // from the camera's aperture, shutter, ISO
environment: (exposure_mode: Some(Auto((min_ev: -2.0, max_ev: 16.0)))),   // metered
```

`Manual` is what every scene had before there was a choice, and a scene that says only
`exposure: 1.0` renders exactly as it did.

`Physical` works it out the way a photographer would. The scene is lit in real units — kilolux,
lumens, candela — so the camera can be set in real ones too, and an 18 % grey card under a known
illuminance reads 0.18.

`Auto` meters the frame and moves towards putting it at middle grey, within an EV range, at a
speed that differs by direction because an eye opens up more slowly than it stops down:

```ron
exposure_mode: Some(Auto((
    min_ev: -2.0, max_ev: 16.0,     // the darkest and brightest scenes it will adapt to
    speed_up: 3.0,                  // stopping down, as the scene brightens
    speed_down: 1.0,                // opening up, as it darkens
    compensation: 0.0,              // stops on top of whatever it metered
))),
```

The meter runs on the GPU and nothing is read back, so nothing stalls, and adaptation advances
by the frame's own step — which means a replay settles on the same value every run.

Pick **Exposure** in the editor's view menu to see the frame in stops from the exposure: grey at
middle grey, warm above it, cool below, white where the highlights clip and black where the
shadows crush.

### Focus pulls from gameplay

A camera can be focused and stopped from gameplay, which is what a shot does and a scene cannot:

```rust
ctx.set_camera_focus(entity, metres);
ctx.set_camera_exposure_compensation(entity, stops);
```

```cpp
set_camera_focus(entity, metres);
set_camera_exposure_compensation(entity, stops);
```

Both return `false` where the entity has no camera, or its camera has no `physical` section: a
lens that does not exist cannot be focused. [`samples/villa_rust`](samples.md) has a
`Photographer` that dollies along a terrace and pulls focus from the colonnade to a robot,
written both ways.

### A scope's lens

A rifle scope that magnifies inside its lens while the world round it stays at the player's
own field of view needs two pictures a frame. A *scope view* is the second: the scene drawn again
from the active camera's own position, along its own forward, through a narrower field of view,
and laid into the frame as a circle, under everything the game's interface draws
([ADR 0154](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0154-a-scope-view.md)):

```rust
let shown = ctx.set_scope_view(Some(ackee::ScopeView {
    fov_degrees: 75.0 / 6.0,       // a 6x scope on a camera with a 75 degree field of view
    center: Vec2::new(0.5, 0.5),   // 0 to 1 from the window's left and top
    radius: 0.3,                   // a share of the window's height
    feather: 0.05,                 // the soft edge, a share of the radius; 0 for a hard one
}));
// ...and when the rifle comes down:
ctx.set_scope_view(None);
```

```cpp
const bool shown = set_scope_view(ackee::ScopeView{75.0f / 6.0f, ackee::Vec2{0.5f, 0.5f}, 0.3f, 0.05f});
set_scope_view(std::nullopt);
```

`fov_degrees` is the vertical field of view inside the lens, held to no wider than the
camera's. The lens stays as it was set, across frames and scene loads, until the game sets it
again or takes it away. It is drawn on the Full tier only: `set_scope_view` answers `false`, and
shows nothing, on the Downlevel tier, in a headless run and on an engine older than ABI 1.55
(`has_scope_view` says whether the engine has the call at all), and a game that wants a scope
there zooms the camera itself. A view that is not one (a field of view not between 0 and 180,
a radius not above 0) is refused and leaves the lens as it was. Graphs have **Set Scope View**
and **Clear Scope View** under Rendering / Camera.

The lens's whole diameter shows `fov_degrees`, so how much bigger a thing looks in it than
round it depends on the lens's size too: `2 * radius * tan(camera_fov / 2) / tan(fov_degrees /
2)` times. A lens 0.3 of the height in radius showing a sixth of a 75 degree camera's view
magnifies about 4.2 times; for an exact `m` times, ask for
`fov_degrees = 2 * atan(2 * radius * tan(camera_fov / 2) / m)`.

The lens shows the terrain, the foliage, crowds and impostors, the opaque and masked meshes,
skinned ones too, the sky with its clouds, the sun with its shadows, the lamps and the decals,
and the fog and haze, all lit as the frame round it is and developed by the same exposure and
tonemapping. It leaves out what blends (glass, particles, water), hair strands, virtual
geometry, meshes shaded by a material graph or morphing in the vertex shader, the player's own
view model, ambient occlusion and screen-space and traced reflections. A level of detail is the
one the camera chose, so a far model can be coarser in the lens than it would be at that
size. It costs a second scene pass over the lens's narrow view, at most 1024 pixels across;
nothing while no lens is set.

### A thermal sight

A *thermal view* draws the frame by how warm things are rather than by the light on them
([ADR 0159](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0159-a-thermal-view.md)):

```rust
let shown = ctx.set_thermal_view(Some(ackee::ThermalView {
    white_hot: true,   // false: black hot
    gain: 1.5,         // how much of the picture a degree takes
    noise: 0.3,        // 0 for none to 1 for an old sensor
    resolution: 0.5,   // the sensor's pixels along each side, a share of the window's
}));
// What glows in it: an entity, and everything under it without heat of its own.
ctx.set_field(deck, "Heat", "kelvin", Value::F32(60.0));
// ...and back to the day sight:
ctx.set_thermal_view(None);
```

```cpp
const bool shown = set_thermal_view(ackee::ThermalView{true, 1.5f, 0.3f, 0.5f});
set_field(deck, "Heat", "kelvin", 60.0f);
set_thermal_view(std::nullopt);
```

Ground, trees, water and models are shaded by the sun on them, their material, the way they face
and their height, so a landscape reads without any setting up (leaves stay near the
air's warmth, so a hull in front of a wood shows). `Heat` is kelvin over the
surroundings: about 8 for a hull that has been driven, 60 for an engine deck, 150 for a barrel after
a few rounds, 900 for a fire, below zero for something cold. The nearest one up the hierarchy wins,
as with an [`Appearance`](appearance.md), and it is seen in no other picture. Change it when it has
changed by a few degrees rather than every frame: each change has the overrides resolved again.

The sky is cold. Fog and haze let far more through than they let light through, and so does smoke,
unless its emitter says [`blocks_thermal`](particles.md); fires, flashes and flares glow by how
brightly they shine, or by the emitter's `heat`. There is no bloom, exposure, highlight or ink in
the picture, and the game's interface is drawn over it as ever, so the reticle is the game's own.

It stays as set, across frames and scene loads. Only the Full tier draws it: elsewhere
`set_thermal_view` answers `false` and the frame stays lit. A [scope's lens](#a-scopes-lens) is not
drawn with it: zoom the camera. Graphs have **Set Thermal View** and **Clear Thermal View** under
Rendering / Camera, and the editor's view menu has **Thermal**.

## Materials

Metallic-roughness PBR:

```ron
material: Some((
    base_color: (1.0, 0.72, 0.18, 1.0),   // linear RGBA
    texture: Some("textures/grid.png"),   // sRGB; multiplies base_color
    metallic: 1.0,
    roughness: 0.25,                      // default 0.6
    emissive: (2.6, 1.2, 0.12),           // linear RGB added on top; values above 1 bloom
)),
```

Texture maps follow the glTF conventions:

```ron
material: Some((
    texture: Some("textures/bricks_color.png"),
    normal_map: Some("textures/bricks_normal.png"),             // tangent space, +Y = +V
    metallic_roughness_map: Some("textures/bricks_orm.png"),    // roughness in G, metallic in B
    occlusion_map: Some("textures/bricks_orm.png"),             // ambient occlusion in R
    emissive_map: Some("textures/bricks_glow.png"),             // sRGB
    metallic: 1.0,                         // the maps multiply these factors
    roughness: 1.0,
    emissive: (1.0, 1.0, 1.0),
)),
```

- A map the scene doesn't name comes from the glTF file, if the mesh has one. When the scene
  gives a material, its factors (`base_color`, `metallic`, `roughness`, `emissive`) apply, so
  set `metallic`, `roughness` and `emissive` to 1 when the maps carry the values. Without a
  scene material, a glTF mesh uses its file's material as it is.
- Occlusion darkens only ambient light, not the sun.
- Color and emissive maps are sRGB; normal, metallic-roughness and occlusion maps are linear.
- Material textures get a full mip chain when they load (built on the CPU, averaging color in
  linear light) and are sampled with trilinear, 16× anisotropic filtering where the GPU
  supports it. Sprite and UI images keep a single level.

### Templates

`template` picks how a material shades and blends:

| Template | Draws |
|---|---|
| `Lit` (default) | Opaque, lit by directional, point and spot lights and ambient light |
| `Unlit` | Opaque, base color plus emissive, ignoring lights |
| `Masked` | Lit, with texels whose alpha is below `alpha_cutoff` (default 0.5) cut out, in its shadow too |
| `Transparent` | Lit and alpha-blended by base color alpha, after opaque surfaces, back to front; casts no shadow |
| `Skin`, `Eye`, `Teeth` | Opaque, shaded as what a face is made of rather than as metallic-roughness; see [Skin, eyes and teeth](#skin-eyes-and-teeth) |
| `Tearline`, `EyeOcclusion` | The two alpha-blended shells around an eye |

`double_sided: true` draws back faces too, shaded as if they faced the camera. glTF files map
`OPAQUE`, `MASK` and `BLEND` to `Lit`, `Masked` and `Transparent`. `normal_scale` and
`occlusion_strength` (both default 1) scale the normal and occlusion maps.

### Mirrored instances

An entity scaled by `(-1, 1, 1)`, or by any scale with an odd number of negative axes, draws
its mesh's mirror image: the same faces are its front, they are lit from the same side, and a
normal map's bumps lean the way they lean in the mirror. A level can place the left-hand copy
of a right-hand model without a second file ([ADR 0153](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0153-six-things-a-game-asked-for.md)).

A mirrored instance is drawn by the vertex path rather than the GPU-driven one, so a great many
of them cost more to cull than as many unmirrored. A physics `TriMesh` collider under a
mirroring scale keeps its triangles' solid sides.

### Swaying in the wind

`sway: true` leans the surface along the wind, further the higher a vertex is above the
entity's own origin — flags, banners, bunting, a sapling. Nothing at or below the origin moves,
so put the entity's origin where the thing is anchored: the foot of the flagpole, the knot in
the rope:

```ron
material: Some((asset: Some("materials/banner.material.ron"), sway: true)),
```

The vertex stage does it, in the forward, shadow and pre-pass paths alike, so the banner waves,
its shadow waves with it, and the waving shows up as motion (for temporal anti-aliasing and
motion blur) rather than as a still surface the camera happens to be moving past. It costs
nothing on a material without the flag: what says how far a surface leans is a number in the
per-object data, and it is zero everywhere else.

How far it leans is the wind's business, not the material's — the wind's direction turns it and
its speed and gusts scale it, so every banner in a scene picks up the same storm. What a
material says is whether the wind moves it at all.

A swaying material stays on the classic vertex path: skinned and morphing meshes do not sway
(a cloak is already being moved by cloth and a skeleton), and a swaying mesh is not drawn by
the [GPU-driven path](gpu-driven.md). [Virtual geometry](virtual-geometry.md) sways it exactly
as the vertex path does. A banner is a handful of triangles, so that costs nothing worth
measuring. Both tiers sway alike.

### First-person view models

A first-person game parents the gun and the hands to the camera, half a metre in front of the
eye. Walk up to a wall and the wall is nearer than the barrel: drawn like the rest of the world,
the gun disappears into it. `view_model: true` draws the surface in front of everything the
world draws:

```ron
// prefabs/viewmodels/coachgun.ron -- parented to Player/Camera/Viewmodel by gameplay
(
    name: Some("Coachgun"),
    mesh: Some(Gltf("models/weapons/coachgun_view.glb")),
    material: Some((view_model: true, metallic: 1.0, roughness: 1.0)),
)
```

The vertex stage squeezes the surface's depth into the tenth of the depth range nearest the
camera (`VIEW_MODEL_DEPTH`). The world is never nearer than the near plane, so every wall,
crate and enemy loses the depth test to the gun; the gun's own parts still test against each
other, so the magazine stays behind the hand that holds it. Keep the camera's `near` at or
below the nearest point of the model — a view model is clipped by the near plane like
anything else.

The rest of the frame sees the gun where it really is:

- **Lighting, toon shading and fog** use its true position, so it is lit and banded like
  everything else and is not fogged by the distance of the wall behind it.
- **The pre-pass depth** — what ambient occlusion, contact shadows, screen-space and ray-traced
  reflections, the ink outline, the temporal filter and the rain read — holds the gun's true
  depth, not the squeezed one. The outline is a clean line around the gun where the depth jumps
  from it to the world, and its internal creases come from the normals as usual.
- **Motion vectors** come from the gun's own last-frame transform, like any mesh with an entity.
  A gun parented to the camera stays still on the screen when the camera turns, and the
  temporal filter leaves it sharp.

Because those passes see the true depth, a wall that is actually *nearer* than the gun — the
case the flag exists for — is nearer in their eyes too: the ink line around the gun lands on the
wall's side of the edge rather than the gun's, and while the camera turns the temporal filter
takes the wall's motion for the gun's outermost pixel and softens it by about a pixel. Inside
its silhouette the gun is unaffected.
- **It is not part of the world.** A view model casts no shadow into any shadow view (whatever
  `cast_shadows` says) and is not in the rain occlusion map, so the player does not carry a roof
  through the rain. It is left out of the voxel clipmap and the ray-traced scene, so it lights
  and reflects nothing but the camera's own view, and it takes no decals and no weather — the
  wall it is poking through is not where the gun is. It still receives the world's shadows at
  its true position.

A view model stays on the classic vertex path, like a swaying material, and works on both
tiers, skinned (arms) or not. [Virtual geometry](virtual-geometry.md) ignores the flag, so keep
view models out of `virtual: true`.

A scene material on a glTF mesh replaces the glTF material's factors (see
[Materials](#materials)): a model whose metallic-roughness map carries the values wants
`metallic: 1.0, roughness: 1.0` (the glTF defaults), and one with an emissive colour or
`KHR_materials_emissive_strength` restates `emissive` (and `layers: (emissive_strength: …)`).
Its maps still come from the file.

### How a material is drawn

Besides how it shades, a material says how it takes part in the frame:

| Field | Default | What it does |
|---|---|---|
| `double_sided` | `false` | Draws back faces too, shaded as if they faced the camera |
| `cast_shadows` | `None` (casts) | `Some(false)` leaves every shadow view: cascades, local-light shadows, the rain occlusion map and the coloured-shadow layer ([A surface that casts nothing](#a-surface-that-casts-nothing)) |
| `sway` | `false` | Leans in the wind ([Swaying in the wind](#swaying-in-the-wind)) |
| `view_model` | `false` | Draws in front of the world, casts nothing ([First-person view models](#first-person-view-models)) |
| `toon` | `None` (follows the scene) | `Some(false)` keeps the surface physically shaded in a toon scene |
| `weather` | `true` | Rain wets it, water pools on it, snow settles on it ([Surface state](#surface-state)) |

### Material files

Put a material in its own `*.material.ron` file to share it. The file holds the same fields as
an inline material:

```ron
// materials/gold.material.ron
(
    base_color: (1.0, 0.72, 0.18, 1.0),
    metallic: 1.0,
    roughness: 0.25,
    emissive: (2.6, 1.2, 0.12),
)
```

and entities name it with `asset`, which replaces the other fields:

```ron
material: Some((asset: Some("materials/gold.material.ron"))),
```

Entities with the same material file, or with equal inline materials, on meshes from the same
source, share one GPU material. Editing a material file while the game or the editor runs
updates every entity that uses it. In the editor, drag a material file from the content
browser onto the Material file field, or double-click it to assign it to the selection.

### Layers

The base material is metallic-roughness, which is one specular lobe and nothing behind the
surface. Clear lacquer over car paint is two lobes; cloth is a lobe GGX does not have; glass is
light that keeps going. `layers` adds those, using the names glTF's material extensions use — so
a model exported with them arrives with them:

```ron
material: Some((
    base_color: (0.7, 0.1, 0.1, 1.0),
    roughness: 0.35,
    layers: (
        clearcoat: 1.0,              // a thin lacquer with its own highlight
        clearcoat_roughness: 0.04,
    ),
)),
```

| Field | What it is |
|---|---|
| `clearcoat`, `clearcoat_roughness` | A lacquer over the surface, with a highlight of its own |
| `sheen_color`, `sheen_roughness` | The retroreflective glow cloth has at grazing angles |
| `specular`, `specular_color` | How much specular reflection a dielectric has, and what colour |
| `ior` | The index of refraction. 1.5 is glass and plastic — the 0.04 a plain shader hard-codes |
| `emissive_strength` | Multiplies `emissive`, so a surface can emit more than one unit |
| `anisotropy`, `anisotropy_rotation` | Stretches the highlight along the tangent: brushed metal, hair |
| `transmission`, `thickness` | How much light passes through, and how deep the volume behind it is |
| `attenuation_distance`, `attenuation_color` | How far light gets in that volume before it is absorbed, and what colour survives |
| `iridescence`, `iridescence_ior`, `iridescence_thickness_min`, `iridescence_thickness_max` | A thin film: soap, oil, anodized metal |

Every field defaults to the value that means *this layer is not there*, so a material without a
`layers` section is exactly the material it was. A layer costs what it is used for and nothing
where it is not: they switch on uniform flags in one shader rather than on a pipeline each.

**Every light sees the layers**, not only the sun: a point, spot, rect or disc light shades a
layered surface through the same coat, sheen and second specular lobe the directional light does,
and so does the environment. A portrait lit by a softbox and nothing else is the case that
requires it — a face shaded by a panel through the base surface alone would read as though the
`Skin` template were not there.

Clearcoat and sheen take maps of their own. Transmission, thickness, iridescence thickness and
anisotropy share one packed map, which is the Full tier's: a WebGL2-class device is promised
sixteen sampled textures a stage and the forward pass has spent all sixteen. There those four
are their factors alone, so the glass is still glass and the brushed metal still stretches --
uniformly, rather than varying across the surface.

Transmission reads a copy of the scene taken after the opaque pass, so green glass tints the red
cube behind it. Thick transmission (`thickness` above zero) absorbs along the path through the
volume, which is what makes a bottle darker at its shoulders than at its wall.

### Surface detail

A height map for parallax and a tiled normal map for the grain the base map has no resolution
for:

```ron
material: Some((
    texture: Some("textures/bricks_color.png"),
    normal_map: Some("textures/bricks_normal.png"),
    height_map: Some("textures/bricks_height.png"),   // linear, 0 deepest, 1 at the surface
    height_scale: 0.04,                                // in UV units
    detail_normal_map: Some("textures/grain.png"),
    detail_scale: 16.0,                                // tiles across the base UVs
    detail_strength: 0.6,                              // 0 by default: off until you ask
)),
```

Parallax walks the height map to find where the eye really lands on a bumpy surface, which is
the difference between a normal map and something with depth in it. A twentieth of a UV unit is
a brick course; past a tenth the silhouette gives the flat surface away. Both are Full-tier
only, and both are ignored on WebGL2-class GPUs rather than being errors.

### Subsurface scattering

Skin, wax, marble and milk are not surfaces that reflect light; they are volumes light goes
into, wanders in, and comes out of somewhere else, reddened by what it passed through. Give the
material a diffusion profile:

```ron
// materials/skin.diffusion.ron
(
    scattering_distance: (4.8, 1.7, 1.1),   // millimetres per channel; red gets furthest
    scattering_color: (0.9, 0.62, 0.5),
    transmission_tint: (0.9, 0.3, 0.2),     // what tints light through a thin part
    thickness_scale: 1.0,
)
```

```ron
material: Some((base_color: (0.9, 0.7, 0.6, 1.0), diffusion: Some("materials/skin.diffusion.ron"))),
```

A lit ear is red at its edge because red light gets millimetres further through skin than blue
does, and that is what `scattering_distance` says. On Full-tier GPUs the lit frame is blurred
across the pixels sharing a profile; on WebGL2-class ones the lighting wraps round the
terminator instead, which is the same idea done in one place rather than across a neighbourhood.

### Skin, eyes and teeth

A face shaded as metallic-roughness reads as painted plastic, however good its maps are. Three
more templates shade it as what it is:

```ron
material: Some((
    template: Skin,
    base_color: (0.78, 0.6, 0.52, 1.0),
    roughness: 0.42,
    diffusion: Some("materials/skin.diffusion.ron"),
    skin: Some((
        lobe_ratio: 2.5,        // the broad lobe, as a multiple of `roughness`
        lobe_mix: 0.15,         // how much of the specular it is
        micro_tiling: 24.0,     // how many times the pore normal tiles
        micro_strength: 0.6,
        micro_fade: 2.0,        // metres at which the pores have faded out
        cavity_strength: 1.0,
        specular_occlusion: 1.0,
        fuzz: 0.2,              // peach fuzz, and how tightly it hugs the silhouette
        fuzz_bias: 3.0,
        region_roughness: (0.75, 1.0, 1.15, 1.0),
        wrinkle_strength: 1.0,
        wrinkles: [             // which shape drives which of the three wrinkle maps
            (map: 0, morph: "browInnerUp", gain: 1.0),
            (map: 1, morph: "noseSneerLeft", gain: 1.2),
        ],
    )),
    region_map: Some("face/regions.png"),
    micro_map: Some("face/pores.png"),
    wrinkle_map: Some("face/wrinkles.png"),
)),
```

Every field of `skin`, `eye` and `teeth` has a default, so a material writes only what it
changes; a file that names the block and nothing in it is still skin. `skin` belongs to a `Skin`
material, `eye` to an `Eye`, a `Tearline` or an `EyeOcclusion` and `teeth` to a `Teeth`, and
naming one on any other template is refused when the file is read rather than ignored when it is
drawn. So is a wrinkle drive naming a map above 2, or drives with no `wrinkle_map` to drive.

A face scatters whether or not it names a profile: `diffusion` (or `skin: (profile: ...)`, which
overrides it) names a `*.diffusion.ron`, and without one the material takes the built-in profile
of what it is — skin, sclera or teeth. A `Skin` material with no profile still scatters like
skin, which is the point of the template.

**`Skin`** scatters through a diffusion profile (`DiffusionProfile::skin()` is the built-in one:
4.4, 1.6 and 0.9 millimetres per channel, from d'Eon and Luebke's three-layer fit and
Christensen and Burley's per-channel profile). Its specular is two GGX lobes rather than one --
the oil film's tight highlight at `roughness`, and the broad skirt the rough layer under it puts
around that, at `roughness * lobe_ratio`, weighted `lobe_mix`. A tiling pore normal adds the
grain a base map has no resolution for and fades out over `micro_fade` metres so it cannot
alias. A cavity factor darkens the highlight in the creases and a specular-occlusion term
darkens the environment's reflection in them. A region mask scales the roughness per region --
forehead and nose, cheeks, lips -- by `region_roughness`, one number per channel. Up to three
wrinkle normal maps blend in as the shapes that drive them fire. And a sheen lobe biased to
grazing angles is the peach fuzz on a cheek.

**`Eye`** is one mesh and one material: no separate cornea. The view refracts at the cornea
(index 1.376), travels `iris_depth` to the iris plane and samples the iris there, so the iris
slides under the cornea as the head turns. A limbus band darkens the iris where it meets the
sclera, a caustic brightens the far side of the iris from the light, a vein map reddens the
sclera, and the pupil dilates between `pupil_min` and `pupil_max` with the light in the scene,
smoothed over time. `pupil_override` fixes it for a shot; so does `Renderer::set_pupil`.

**`Teeth`** scatters through a short profile and darkens towards the back of the mouth along
`v`, so a molar behind a closed lip does not glow.

**`Tearline`** and **`EyeOcclusion`** are the two small primitives around an eye: a wet,
fully smooth, specular-only strip where the lid meets the eye, and a transparent shell that
darkens what is behind it, standing in for the contact shadow the lid casts. Both are optional
and a character without them looks right.

A WebGL2-class GPU is promised sixteen sampled textures a fragment stage and the renderer
already binds exactly sixteen, so none of these maps is a new binding: they ride in the slots a
face was never going to use for what they were named after.

| Slot | `Lit` | `Skin` | `Eye` |
|---|---|---|---|
| `texture` | albedo | albedo | sclera albedo |
| `normal_map` | normal | normal | normal |
| `metallic_roughness_map` | roughness G, metallic B | roughness G | roughness G |
| `occlusion_map` | AO in R | AO in R, cavity in G | AO in R |
| `emissive_map`, which a face names `region_map` | emissive | region mask, one region per channel | the iris |
| clearcoat (from the glTF), which a face names `micro_map` | coat R, its roughness G | the tiling pore normal, in X and Y | the vein map, in R |
| sheen (from the glTF), which skin names `wrinkle_map` | sheen RGB, roughness A | three wrinkle maps stacked in rows: X and Y are the normal, B is that map's region | -- |

So a `Skin` material has no emissive, no clearcoat and no sheen map of its own, and an `Eye` has
no emissive or clearcoat. `Teeth`, `Tearline` and `EyeOcclusion` use only the first four slots.

On the Downlevel tier the maps are the same and three things stand in: the lighting wraps round
the terminator rather than blurring across a neighbourhood, the iris is offset by the view
vector's tangent-space direction rather than truly refracted (which is the same formula to first
order), and the two specular lobes become one at the roughness they average to.

### Decals

A bullet hole, a puddle, a scorch mark, a stencilled number on a crate. A decal is a box that
paints whatever surface is inside it:

```ron
(
    name: Some("Puddle"),
    transform: (translation: (2.0, 0.02, -3.0), scale: (1.6, 0.4, 1.6)),
    decal: Some((
        image: Some("decals/puddle.png"),
        roughness: 0.05,
        color_blend: 0.2,      // how much of the surface's own colour it replaces
        surface_blend: 1.0,    // how much of its roughness and metallic
        angle_fade: 60.0,      // degrees from facing the projector
        edge_fade: 0.15,       // fraction of the box to fade up over
    )),
),
```

The box is the entity's unit cube, scaled and rotated by the transform, and it projects along
the entity's -Z. `angle_fade` is what keeps a mark on a floor off the skirting beside it, and
`edge_fade` is what keeps the box from having a visible edge. A puddle changes the roughness and
leaves the colour where it was, which is `surface_blend: 1.0` with a low `color_blend`.

Decals paint [terrain](terrain.md#rendering) too, so a tyre track, a scorch or a puddle on the
ground is a decal rather than a layer painted into the terrain. On the ground a decal's normal
image is read along world X (its red) and -Z (its green), the way the terrain's own layers read
theirs, and the weather lies on top of it as it does on a mesh: a decal's track fills with rain
like the mud around it. A view model takes none, and neither do traced reflections, on meshes
or on the ground.

Up to 4,096 decals a frame, on Full-tier GPUs, sorted into the same clusters as the lights so a
pixel only tests the decals near it; where more than 64 overlap one cluster, the first 64 in the
scene's order paint. A scene can use sixteen different decal images, and a decal whose image did
not fit paints its colour alone, with a warning. WebGL2-class GPUs draw none.

### Global material parameters

How wet the street is, or how far into the night it is, is one number many materials multiply
by. Name them in the scene and have materials reference them:

```ron
environment: (parameters: { "wetness": (1.0, 1.0, 1.0, 1.0) }),
```

```ron
material: Some((roughness: 0.8, roughness_parameter: Some("wetness"))),
```

Writing the parameter changes every material that names it, in the frame it changes, without a
single one being rebuilt. `base_color_parameter` (rgba), `roughness_parameter` (x) and
`emissive_parameter` (rgb) are the three slots a material has. Volumes override parameters by
name, so a street can be wet in one district and dry in the next, and gameplay writes them too:

```rust
ctx.set_material_parameter("wetness", [1.0, 1.0, 1.0, 1.0]);
```

```cpp
set_material_parameter("wetness", {1.0f, 1.0f, 1.0f, 1.0f});
```

A parameter nobody has set reads as ones, so a material that multiplies by one nothing has
written is a material that has not changed. Thirty-two named slots a scene.

The renderer writes one parameter of its own, `wind`, whenever the world's wind is set: x and z
of the direction it blows (horizontal and unit length), the speed in metres a second, and how
hard it is gusting, from 0 to 1. It is an ordinary named parameter, so a material or a graph
reads it the way it reads any other — and a scene that never sets a wind never spends a slot
on it.

## Material graphs

A material can be a graph instead of a template: a `*.matgraph.ron` built on the same canvas as
gameplay graphs (Phase 74, [ADR 0117](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0117-material-graphs.md)). You wire texture
samples, parameters, maths, noise, panners, Fresnel, functions and layers into one output node.
The engine lights the result exactly as it lights a template. A graph says what the surface *is*
at a point; how light falls on it stays the renderer's.

### Making one

**New Graph › Material Graph** in the content browser writes a graph with its `Surface` node.
`graph.create` with `kind: "material"` does the same over MCP. The output node names the domain:

| Output node | What the graph is |
|---|---|
| `Surface` | A mesh's material. Its pins are the surface interface: base colour, metallic, roughness, normal (tangent space), occlusion, emissive, opacity and opacity mask, subsurface colour, clear coat and its roughness, anisotropy, and a world-position offset of at most 1 m, which compiles but which no draw applies yet. Its settings are `blend` (`Opaque`, `Masked`, `Translucent`), `shading` (`Lit`, `Unlit`), `two_sided` and `alpha_cutoff`. |
| `PostProcess` | A post effect (63c). A `*.post.ron` names the graph as its `shader`. Scene Color is the picture at the effect's stage. |
| `Decal`, `LightFunction`, `FogDensity`, `Ui` | These compile and preview. The passes that run them are follow-up work. |
| `FunctionOutput` | A material function: placed in other graphs as a `Material Function` node. A *layer* is a function whose outputs are named `BaseColor`, `Normal`, `Roughness`, `Metallic`, `Occlusion` and `Emissive`. |

A material file uses a graph by naming it as its `parent`. Its `parameters` override the graph's
by name:

```ron
(
    parent: Some("materials/dissolve.matgraph.ron"),
    parameters: {
        "Glow": Vector((9.0, 2.6, 0.45, 1.0)),
        "NoiseScale": Scalar(6.0),
        "Moss": Texture("textures/moss.png"),
        "Checker": Switch(false),
    },
)
```

A parent can be another material file, through any number of files. The nearest file that sets
a parameter wins. A scene can also name a graph inline: `material: Some((parent:
Some("x.matgraph.ron")))`. The flags `double_sided`, `cast_shadows`, `weather`, `porosity`,
`sway`, `view_model` and `toon` still apply. The template's maps and factors do not.

### One entity's parameters

Gameplay can also set a graph material's parameter on one entity, over its material file's value
(ABI 1.51): the entity draws with a copy of each graph material it wears, the shared material is
untouched, and the values replicate with the entity.

```rust
ctx.set_material_parameter_on(crate_entity, "Glow", [9.0, 2.6, 0.45, 1.0]);
let glow = ctx.material_parameter_on(crate_entity, "Glow"); // Option<[f32; 4]>
ctx.clear_material_parameters_on(crate_entity); // back to the shared material
```

```cpp
const float glow[4] = {9.0f, 2.6f, 0.45f, 1.0f};
set_material_parameter(crate_entity, "Glow", glow);
auto value = material_parameter(crate_entity, "Glow"); // std::optional<std::array<float, 4>>
clear_material_parameters(crate_entity);
```

A read gives the entity's own value, else the material file's, else the graph's default. Graphs
have **Set Entity Material Parameter**, **Entity Material Parameter** and **Clear Entity Material
Parameters** under Rendering|Materials. A name no material has is kept and ignored, so gameplay
answers the same in a headless run.

### Nodes

- **Inputs:** texture coordinate (set 0 or 1), world position, vertex normal, view direction,
  camera position, vertex colour, mesh paint's weights, time (the fixed-step clock, so a replay
  pans the same), screen position, pixel depth, scene colour, depth fade, wetness, and the
  dynamic GI's irradiance.
- **Parameters:** scalar, vector, Phase 19's global parameters (set from gameplay by name),
  and static switches.
- **Textures:** sample, triplanar, world-aligned, normal map, parallax UV and detail normal.
- **Maths:** add, subtract, multiply, divide, min, max, power, lerp, clamp, saturate, one
  minus, abs, floor, frac, sqrt, sin, cos, step, smooth step, if, dot, cross, normalize, length,
  distance, combine, split and constants.
- **Effects and functions:** noise (value noise, hashed on integers so the CPU and every GPU
  agree), panner, Fresnel, material function, layer blend, custom WGSL, and preview value.

A wire takes any width to any. A scalar is widened, and a vector keeps the leading components it
needs. A static switch picks its branch when the material is cooked, so the branch not taken
costs nothing.

A **custom WGSL** node is a function body over the inputs you declare (`uv:vec2, t:f32`). naga
compiles it alone, and it is refused unless it is exactly that one function. It sees its inputs
and nothing else.

### Both tiers

Every material has the template's ten texture slots on the Full tier and seven on Downlevel. The
Downlevel tier's sixteen sampled textures a fragment stage are shared with the frame's lights,
shadows and sky. A texture parameter named after a slot (`base_color`, `normal`, ...) takes
that slot, and the others fill the free ones. The Downlevel tier refuses a graph that samples
more than seven textures. It also refuses Scene Color, Depth Fade and Dynamic Irradiance, and says
why (only the Full tier binds the frame copy, has a depth slot left, and runs the GI's compute
passes). On Downlevel, parallax and the detail normal pass through, as a template's do.

### Pipelines and cost

A graph's pipelines are built when the scene that uses it loads. These are its forward, depth
reuse, pre-pass, shadow (masked) and G-buffer pipelines, built on the worker pool. Every
registration logs the running count and time. More than 256 graphs logs a warning. Instances of
a graph share its pipelines. Drawing frames builds none.

The graph panel shows each tier's compile result and a naga instruction estimate. Its preview
draws the material on a sphere, cube or plane, or the selected node's value, using the CPU
evaluator. `material.compile` and `material.preview` give the same over MCP.

A graph material's draws take the vertex path. The GPU-driven meshlet path keeps its template's
shading; [virtual geometry](virtual-geometry.md) draws a graph material through its graph.

### Templates are graphs too

`ackee_material::template` writes each template's recipe as a graph:

- map × factor × global parameter;
- the normal map unpacked and scaled;
- parallax and the detail normal.

`ACKEE_MATERIALS_AS_GRAPHS=1` draws every template through its graph, and the picture is byte for byte the same. Faces and layered (glTF-extension) materials
stay templates.

## Lights and shadows

Light values use physical units, with the kilolux as the renderer's unit of illuminance.

**Directional lights** (suns) shine along the entity's forward direction (-Z), so rotate the
entity to aim them. `intensity` is illuminance in kilolux: 1 is an overcast day.

```ron
directional_light: Some((color: (1.0, 0.95, 0.85), intensity: 1.1, ambient: (0.16, 0.19, 0.25), shadows: true)),
```

Up to four light a scene. The main one, the first with `shadows` (or else the first), casts
cascaded [shadows](#shadows) and gives the ambient light (unless a [sky](#sky-and-atmosphere)
or [light probes](#baked-lighting) light the scene); the others only add direct light.

**Point lights** shine in every direction from the entity. `intensity` is luminous power in
lumens (a 60 W bulb gives about 800), and the light fades smoothly to nothing at `range` meters:

```ron
point_light: Some((color: (1.0, 0.8, 0.5), intensity: 800.0, range: 8.0)),
```

**Spot lights** shine a cone along the entity's forward direction. `intensity` is luminous
intensity in candela along the axis; the light is at full strength within `inner_degrees` of the
axis and fades to nothing at `outer_degrees`:

```ron
spot_light: Some((intensity: 400.0, range: 15.0, inner_degrees: 20.0, outer_degrees: 30.0)),
```

In fog a spot light draws a shaft ([below](#fog)). `volumetric` (the inspector's **Fog
intensity**, 1 by default) scales that shaft and nothing else: a flashlight at 0.5 lights a
tunnel at full strength while the air in front of it is a soft cone, and 0 draws no shaft at all.
Gameplay can change it every frame with `set_field(entity, "SpotLight", "volumetric", ...)`.

Point and spot lights fall off with the square of the distance, as real lights do, so a light
1 m away is four times as bright as the same light 2 m away. Lights whose range doesn't reach
into the view are skipped. Ackee sorts lights into a grid of cells across the view (clustered
shading), so each pixel only considers the lights near it: Full-tier GPUs shade up to 4096 point
and spot lights a frame, WebGL2-class GPUs up to 170 (the nearest to the camera when there are
more).

A light that is off costs nothing. A point, spot, rect or disc light whose intensity or colour is
zero (or so near it that no exposure lifts it off black: under a ten-thousandth of a candela in
its strongest channel) is left out before anything else sees it, so it takes no place in that
budget, no cluster lists, none of the tier's shadow slots and no fog beam. A game can switch a
whole circuit of lights off by setting their intensity to 0 (with `set_field`, as Fogbound's
generators do) and switch them back on the next frame, and nothing is allocated either way: the
buffers are sized for the budget, not for the lights.

### Area lights

A point light is a point, and what it casts has a hard edge. Real lights have a size, and the
size is where a penumbra comes from. Every light can have one:

```ron
point_light: Some((intensity: 800.0, range: 8.0, radius: 0.1)),         // a bulb, not a point
spot_light: Some((intensity: 9000.0, range: 16.0, radius: 0.08)),
directional_light: Some((intensity: 12.0, angular_diameter: 0.545)),    // the sun, in degrees
```

and two sections are area lights outright — a rectangle and a disc, shaded against the whole
shape rather than a point on it:

```ron
rect_light: Some((intensity: 5200.0, size: (2.4, 1.2), range: 14.0, two_sided: false)),
disc_light: Some((intensity: 3000.0, radius: 0.5, range: 10.0)),
```

Both shine along the entity's forward direction (-Z), and `intensity` is luminous power in
lumens over the whole shape. They light a scene the way a softbox does: the highlight on a
sphere is the shape of the light, and what they throw has a penumbra that widens with the
distance to what casts it.

### Photometric profiles and colour temperature

A real luminaire does not throw a cone with a soft edge; it throws whatever its reflector makes.
Manufacturers publish that as an `.ies` file, and a spot light can wear one:

```ron
spot_light: Some((intensity: 9000.0, range: 16.0, profile: Some("downlight.ies"))),
```

The profile is a *shape* and not an amount — the light keeps its own `intensity` — so swapping
profiles changes where the light goes and not how much of it there is. A downlight whose profile
is a ring puts a dark patch directly under itself, which a cone cannot do.

Every light also has a `temperature` in Kelvin, which multiplies `color`:

```ron
directional_light: Some((intensity: 12.0, temperature: 5100.0)),   // a low sun
point_light: Some((intensity: 800.0, temperature: 2700.0)),        // a warm bulb
```

6500 K is white and leaves `color` alone. Below it warms and above it cools, on the blackbody
curve, so a scene can be lit in the units a gaffer would use.

### Shadows

The main directional light casts shadows up to 80 m from the camera, in cascades: nearby
shadows are sharp and distant ones cover more ground (four cascades on Full-tier GPUs, two on
WebGL2-class ones). Point and spot lights cast shadows when you ask:

```ron
point_light: Some((intensity: 1200.0, range: 8.0, shadows: true)),
spot_light: Some((intensity: 600.0, range: 12.0, outer_degrees: 35.0, shadows: true)),
```

The eight shadowed point and spot lights nearest the camera get shadows (two on WebGL2-class
GPUs); the rest light without them. Masked materials cut their holes into shadows too.

#### Softer, and in contact

```ron
environment: (shadows: (distance: 90.0, cascades: 4, resolution: 2048, soft: true, contact: true)),
```

`distance` is how far from the camera the main light casts (80 m by default), `cascades` how
many slices that is cut into (`0` means the tier's own count) and `resolution` the size of each
one.

`soft: true` turns on percentage-closer soft shadows: the shadow looks for what is casting it,
and widens the filter by how far away that turned out to be. The width comes from the light's
own size — the sun's `angular_diameter`, a local light's `radius` — so a shadow's edge is sharp
where it meets the thing casting it and soft a few metres away, which is what a shadow does.

`contact: true` adds a short screen-space march towards the light for the dark line where an
object meets the floor. A cascade covering eighty metres has nothing like the resolution for
that, and without it everything looks very slightly as though it is floating. The march sets off
a little above the surface, more the more edge-on the camera sees it, so a floor seen at a
grazing angle under a low sun does not find itself in the way.

**Both default off**, so a scene that says nothing about shadows gets exactly the cascades it
always had. Turn them on in a volume to pay for them only where the camera can see the
difference.

Transparent casters tint rather than block: a green glass panel throws a green shadow, which is
what light through glass does.

#### A surface that casts nothing

A material can leave the shadow views altogether — the cascades, spot and point light shadows,
the rain occlusion map and the coloured-shadow layer:

```ron
material: Some((template: Unlit, emissive: (6.0, 5.0, 3.0), cast_shadows: Some(false))),
```

(`cast_shadows: false` on the renderer's own `MaterialDesc`). It is for a surface that is a
*light source* rather than a thing light falls on: a lightning bolt, a neon tube, a muzzle
flash. An emissive mesh in a cascade is a hole in the daylight the shape of the lamp, which is
the opposite of what it is there for. `None`, the default, casts.

A material that turns it off takes the classic vertex path even where its mesh carries meshlets,
for the same reason a swaying one does: the GPU-driven cull picks its casters from the arena and
has no material to ask. Virtual geometry has no such escape and casts whatever this says.

## Sky and atmosphere

There are two skies. One is a photograph and one is computed.

### An HDR image

Name an equirectangular HDR image (`.hdr`, the usual "lat-long" panorama) in the scene's
`environment` to put a sky behind everything and light the scene with it:

```ron
environment: (skybox: Some("skies/dusk.hdr"), sky_intensity: 1.0),
```

The sky replaces the main light's hemisphere ambient term: surfaces facing a bright part of the
sky are lit by it, and shiny surfaces reflect it (rougher ones reflect a blurrier sky). Occlusion
maps darken it. Directional, point and spot lights add their direct light as before, so a sun in
the image still needs a directional light to cast shadows. The image's values are radiance in
the renderer's units: a uniform sky of 1.0 lights a white floor as brightly as a 1 kilolux sun
overhead.

Filtering the image takes a moment, so [cooking](packaging.md) does it ahead of time; loose files
are filtered when the scene loads. Both GPU tiers draw the sky and its light the same way.

### A computed one

The trouble with a photograph is that the sun in it is wherever it was when the photograph was
taken. Move the scene's directional light and the shadows move while the sky stays put, and a
time of day becomes a folder of images and a cross-fade.

Put a `sky_atmosphere` section on an entity instead and the sky is *computed*, from air:

```ron
(
    name: Some("Sky"),
    sky_atmosphere: Some((
        mie: 6.0e-3,               // haze: what puts the glow around the sun
        mie_anisotropy: 0.76,      // how tight that glow is
        sun_angular_diameter: 0.545,
    )),
),
```

Everything else has a default that is Earth on a clear day: Rayleigh scattering (why the sky is
blue), an ozone layer (why twilight stays blue instead of going grey), a ground albedo, a planet
radius and the height of the air over it.

Whichever directional light casts the shadows is the sun. Point it four degrees above the
horizon and the whole scene goes orange — the sky, the ambient light, the haze between you and
the colonnade, and the colour of what the sun is still reaching — because all of it is read from
the same tables rather than dialled in separately. The light flagged `moon` (or, in a scene
written before that flag, the second directional light) is the moon and gets a disc of its own.

**The sky lights the scene.** The reflections and the ambient light are read from the sky
itself every frame, so a procedural sky needs no bake, and the light in the frame is the light in
the picture by construction rather than by someone matching them.

Both GPU tiers build it. WebGL2-class ones leave out the aerial-perspective table, so distant
objects take the haze without the sun's colour bleeding across them.

The aerial-perspective table is the air between the camera and whatever the scene drew, and only
that. A scene at `altitude: 0.0` stands the camera on the planet's surface, so a ray tipped
below the horizon meets the planet's ground at once; the sky stops such a ray there and shows the
ground, but the table goes on to the scene's own surface — a floor, a road, the bottom of a mine
forty metres down — through air as thick as at sea level. (Until the fix it stopped too, a few
metres either side of zero from one texel to the next, and lit half the texels of every floor
seen from above with the planet's sunlit ground: square blotches wherever the floor was dark.)

### Night

A sky with the sun under the horizon is not black, and since 21j it is not drawn as though it
were. Two things fill it.

**The moon's own scattering.** The same integral the sun's term takes, pointed at the moon and
multiplied by what the moon light is putting out — so a moonlit sky is a dim blue sky with the
moon's glow around the disc, rather than a disc on black. It costs half the steps the sun's term
takes and is skipped entirely in a scene whose moon light is off.

**Stars.** A procedural field: direction space is cut into cells, a tenth of them hold a star,
and where each one sits, how bright it is and how fast it twinkles all come out of the same hash
the rest of the engine's seeded work uses. So the sky is the same sky every run and a replay
records it. The field fades in over the last couple of degrees of the sun's elevation — twilight
— and a cloud deck hides it, because the stars are added to the sky before the deck is
composited over it. Both tiers. A scene that wants the real sky can name a star catalogue in
place of the hashed field, and turn on the Milky Way and the moon's phase: see
[The night](skies.md#the-night).

**A night with no sun.** A scene that is always night can leave the `sun` out and give its
`moon` light shadows: the moon is then the key light, casting the cascades, and the sky still
draws the night around it rather than a day lit from the moon's direction. See
[Weather and time of day](weather.md#the-clock-the-sun-and-the-moon).

## Clouds

A deck of cloud overhead, on both tiers, through a `volumetric_clouds` section in the scene's
`environment`:

```ron
environment: (
    volumetric_clouds: Some((
        bottom: 1500.0,    // metres above the world's origin
        top: 4000.0,
        density: 0.012,    // what a metre of solid cloud takes out of the light
        detail: 1.0,       // billow size, as a multiple of the default
        wind_scale: 0.35,  // how much of the weather's wind carries the deck
        shadow: true,
        fly_through: false, // true for a camera that goes up among the clouds
    )),
),
```

With `fly_through` the deck is marched against the scene instead of painted on the sky: a cloud hides
what is behind it, is seen from above, closes round a camera inside it, and is lit by the moon once
the sun has set. It costs more, most just under the clouds, and only the Full tier draws it; elsewhere the
deck is the painted one.

It needs a `sky_atmosphere` in the scene and a [`weather`](weather.md) section to drive it. The
deck hangs in the atmosphere and takes the light on it from the sky-view table; how much of it
there is at any moment is the weather's `cloud_cover`, which walks between presets, so a storm
rolling in is a storm rolling in without anything here changing. A scene with no section, a
scene with no procedural sky, or a `cloud_cover` of zero draws no cloud at all and renders the
frame it rendered before there were any, byte for byte.

**Three things make a cloud, and they are separate on purpose.**

*The weather map* is how much of the sky is cloud over each point of ground: three octaves of
Perlin gradient noise, each turned as well as scaled, thresholded by `cloud_cover` and scrolled
by the wind. It is a *function* and holds no texture, which is what lets five shaders — the ray
march, the shadow map, the flat layer, the sky-view table and the forward pass — all ask it the
same question and get the same answer, including the ones with no spare binding to read a
texture with.

*The shape and detail volumes* are Perlin–Worley and Worley, 128³ and 32³ of `Rgba8Unorm`,
generated once at startup by a fragment pass a slice at a time (the same way the
aerial-perspective table is filled, and for the same reason: the Downlevel tier draws clouds too
and has no compute pass). They are a function of their texels and of nothing else — no clock, no
scene seed — so two runs generate the same two volumes and a replay of a sky is the sky it
recorded. There is no cooked `ACKVOL` file; eight megabytes of noise is faster to make on the
GPU than to read from disk.

*The slab* is a flat layer between `bottom` and `top`. Not a shell around the planet: a shell is
right at the horizon and wrong everywhere a game is played, and the atmosphere's own tables put
the air's curve back in behind the deck. What a slab cannot do is the dense white band a real
sky shows at the horizon, so the deck fades out over the last few degrees above it.

### What it costs and what each tier draws

| | Full | Downlevel |
| --- | --- | --- |
| The deck | a ray march, 40 steps, quarter resolution, temporally reprojected | one crossing of the slab's middle, quarter resolution |
| Lighting | six steps up the sun ray, four octaves of multiple scattering, ambient from the sky-view table | a one-tap lit-and-shadowed gradient from the same weather map |
| Shape volume | 128³ | 64³ |
| Detail volume | 32³ | none |
| Cloud shadow map | 512², sampled in the frame group | 512², the same map, evaluated per pixel instead |
| Lightning inside the deck | yes | yes |

At 1080p on an RTX 4070 (Vulkan), the march costs **1.4 ms** over a scattered sky and **1.1 ms**
over an overcast one (an overcast sky is *cheaper*: every ray hits cloud on its first step and
stops early, while a scattered one strides through kilometres of clear air before it finds
any). The shadow map is **0.06 ms**, and the cloud term the sky-view table marches takes that
pass from 0.27 ms to 0.34 -- **0.07 ms** -- so the feature is about **1.5 ms** in all against the
2 ms the phase budgets for it. A clear sky costs
nothing: the passes are not in the graph.
`cargo test -p ackee_render --test clouds -- --ignored --nocapture clouds_cost` re-takes it.

### The shadow on the ground

The deck throws a shadow, and it is the part of a cloud a player standing under one actually
sees. A 512² `R8Unorm` map over four kilometres of ground around the camera — eight metres a
texel, wider than any shadow cascade — holding what the deck leaves of the sun over each column.
It is rendered by one fragment pass from the weather map alone: a cloud's billows are half a
kilometre above the ground they shade and their edges have been carried away by the distance
long before they arrive, so what the map integrates is the column.

Both tiers render it, with the same shader, which is why the two tiers' shadows are the same
shadow rather than two models that were meant to match. What differs is how the shading reads
it: the Full tier binds it in the frame group and takes one filtered tap, and the Downlevel tier
— whose sixteen sampled textures a stage are spent — evaluates the same function per pixel and
gets the same answer for some arithmetic instead of a binding. It dims the sun in `shadow_factor`
(`common/lighting.wesl`), which is where the forward pass, the terrain, the lit particles *and*
the fog's froxels all ask, so a shaft of light under a cloud is a shaft of light under a cloud.

`DebugView::CloudShadow` draws the map over the finished scene, north up and east right, as the
rain occlusion view does.

### Feeding the light back

Two things close the loop, so that an overcast scene goes flat and grey without anything being
told to.

- **The sky-view table marches a cheap eight-step cloud term**, so the table's mips — which are
  the ambient light and the rough reflections — have the deck in them. The picture then gets the
  real marched deck over the top, and the two do not double-count: the composite multiplies
  whatever the table held by the marched deck's own transmittance, so wherever the real deck is
  opaque the cheap one is multiplied away.
- **The deck is composited over the sky before the fog**, which is also, and for free, what hides
  the sun behind a cloud: the disc is added to the sky first, so a deck that lets nothing through
  leaves nothing of it.

### What it does not do

- **The horizon.** A flat slab seen edge-on is tens of kilometres of cloud along one ray, all of
  it in the thin bottom of the deck; forty steps cannot resolve that, so the deck fades into the
  sky over the last few degrees rather than drawing the white band a real sky has there. The
  weather's `sky_events` can draw a band of distant cloud, and a high cirrus layer, over the sky
  behind it ([Weather over the world](weather-map.md#the-sky)).
- **One deck.** The weather field's cloud type (stratus, cumulus or cumulonimbus) reshapes the
  deck as a whole; there are never two marched decks at different heights.
- **No shadow in the deck from the scene.** Nothing in the world casts into the clouds, which at
  a kilometre and a half up is a distinction without a difference.
- **Reprojection, not accumulation.** The march blends with one reprojected history rather than
  keeping a per-pixel sample count, so a camera that whips round shows a frame or two of a
  softer deck.


## Global illumination and reflections

Direct light is what a light sends at a surface. Everything below is what happens after that:
light that has bounced, and light that arrives as a reflection.

### Baked lighting

Sunlight bouncing off a red wall tints the ground beside it, and a room with one window is dark
in its corners. To get that, give an entity a **light probe volume** and bake it:

```ron
(
    name: Some("Yard probes"),
    transform: (translation: (0.0, 1.2, 0.0)),
    light_probes: Some((size: (20.0, 3.0, 20.0), spacing: 1.0, samples: 256, bounces: 2, file: "lighting/yard.probes")),
),
```

The volume is a box of `size` meters centered on the entity, with a probe about every `spacing`
meters (at most 64 along each side). Run `ackee bake` (or **Project > Bake Lighting** in the
editor): it traces the scene's light at every probe, with `samples` rays and `bounces` bounces,
and writes `file`. Surfaces inside the box then take their ambient light from the probes instead
of the sky or the main light's ambient color, both on Full-tier and WebGL2-class GPUs. Moving
objects are lit by the probes too.

- Baking uses material colors (not textures), emissive surfaces, every light and the sky.
- Bake again after moving walls or lights; the file doesn't update itself.
- Probes that end up inside walls or under the floor are detected and ignored. Start the box a
  little below the floor, so the lowest surfaces have valid probes above them.
- Only one volume lights the scene at a time.
- Direct light and shadows still come from the lights at runtime; the probes add the bounced
  light and the sky's light.

#### Baking on the GPU

`ackee bake --gpu` (or **Project > Bake Lighting on the GPU** in the editor, then Bake Lighting)
traces the same paths in a compute shader instead: the same rays, bounces and random numbers as
the CPU, on any GPU that runs the Full tier — no ray-tracing hardware needed. It is several times
faster where the tracing is the work (seven times on the night market at 2,048 samples and four
bounces, on an RTX 4070 against 12 CPU threads), and many times faster under a `sky_atmosphere`,
whose sky the CPU computes for every ray that reaches it and the GPU reads from a table computed
once; `ackee bake` prints the time it took and the probes it baked a second, and
[`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#baking-on-the-gpu-phase-34)
has the numbers.

The CPU stays the default, and the probe files it writes are the same bytes on every machine. A
GPU bake is the same bytes every time *on the same GPU and driver*, and within a fraction of a
percent of the CPU's: GPU arithmetic rounds a little differently, so now and then a ray that
grazes an edge goes the other way, and the procedural sky comes from a table (within a quarter of
a percent of the model where it reaches a probe). Bake on the CPU for files you commit and compare; use the GPU
while you iterate, or for a final bake at many more samples than the CPU would finish.

Without a suitable GPU, `ackee bake --gpu` stops and says why; the editor bakes on the CPU instead
and says why in the log.

#### Keyframes by hour

A bake freezes one sun position, which is exactly wrong for a scene whose sun moves: the bounce
light in a courtyard comes off the west wall in the morning and the east wall in the evening.
Give the volume a list of hours and it is baked once per hour instead:

```ron
light_probes: Some((
    size: (20.0, 3.0, 20.0), spacing: 1.0, samples: 256, bounces: 2,
    file: "lighting/yard.probes",
    times: [6.0, 9.0, 12.0, 15.0, 18.0, 21.0],
)),
```

`ackee bake` then writes one file per keyframe — `lighting/yard.06.00.probes`,
`lighting/yard.09.00.probes` and so on, the hour spelled with two digits either side of the dot
(`13.50` is half past one) and the `.probes` extension left last — and never writes
`lighting/yard.probes` itself. For each hour the sun and moon (the lights flagged `sun` and
`moon`) are put where the time of day, the latitude and the date put them and faded out below
the horizon, exactly as the running game turns them, so a keyframe is the hour it says it is.
The latitude
and date come from `environment.weather`; a scene with no weather section is baked at 45° north
on day 172, the June solstice.

At runtime every keyframe is loaded with the scene — an L1 probe is 56 bytes, so a day of them
is a few hundred kilobytes — and the engine follows the clock through them, blending the two
keyframes the time of day falls between, probe by probe. The blend moves in sixty-fourths of the
gap between them, so the light fades from one to the next and most frames upload nothing.

Only a procedural `sky_atmosphere` follows the sun in a bake — a cooked `.hdr` skybox lights every
keyframe as the sky it was cooked as. At night the atmosphere goes dark rather than moonlit,
because the sky is the sun scattered; a `moon`-flagged light still lights surfaces directly, so
a midnight keyframe is moonlight without a moonlit sky.

### The voxel clipmap

Baked probes cannot follow a door opening or the sun moving, so the Full tier has lighting that
updates while the game runs ([Turning it on](#turning-it-on)). Underneath it, every frame that
asks for it, the engine turns the scene around the camera into voxels, which the lighting passes can trace
far more cheaply than triangles.

Three grids of 64 x 64 x 64 voxels sit around the camera, each four times coarser and four
times wider than the last: 16, 64 and 256 meters across by default. Each voxel keeps the albedo
and the normal of a surface passing through it, and then the light leaving it — the sun through
its shadows, every lamp in range, and whatever the material emits. The probes below trace it on
a GPU without ray queries, and so do the [reflection probes](#reflection-probes) on any.

Pick **Voxels** in the editor's view menu to see it: the renderer marches a ray per pixel
through the clipmap and draws the light in the voxel it meets, tinted by the grid it came from
— red for the finest, then green and blue — which shows the scene the lighting will trace, how
it is lit, and where each grid ends. Turn the sun down and the view darkens with it. The
clipmap is only built while something needs it, so choosing another view costs nothing again.

The ground is in it too, straight from the terrain's height samples, holes and painted layers.

Most of a level never moves, and the clipmap knows it: anything that has stood still for eight
frames is voxelized once and kept, and a frame only voxelizes what moved on top of that. A
grid is rebuilt when the camera carries it a whole voxel along, or when something in it that
was standing still moves, changes colour or disappears. You don't have to mark anything as
static, and the voxels are exactly the ones a full rebuild would give.

Three things it leaves out for now: characters and other skinned meshes aren't voxelized, grass
and trees aren't either, and a surface's color comes from its material's base color (or a
terrain layer's), not from its texture.

### Probes that follow the light

Above the clipmap sits a grid of probes, two nested boxes of 16 x 8 x 16 of them around the
camera, a metre apart in the finer one. Each probe traces 128 rays through the voxels (or the
ray scene, on a [GPU that traces](#hardware-ray-tracing)) and keeps
what it found: how much light arrives from every direction, and how far away the walls in each
direction are. An eighth of the probes redo that every frame, so the whole grid keeps up with a
door opening or the sun moving within eight frames, and each probe's answer settles over the
frames it updates in.

A probe that lands inside a wall or under the floor would only ever see the inside of the
world, so each one also works out where it should sit: it steps out of whatever it is buried
in, by up to half the spacing, and stops counting until it finds itself in the open again.

Pick **Probes** in the editor's view menu to watch it happen: every probe is a small ball
shaded with the light it holds, over a dim view of the voxels, and the ones that gave up are
dark grey dots.

### Turning it on

```ron
environment: (dynamic_gi: true),
```

Surfaces then take their indirect light from the probes wherever the probes reach: a red wall
tints the floor beside it, a room brightens when a door opens onto a lit one, and the whole
thing follows the sun. Light from the next room stays in the next room — each probe knows how
far away the walls around it are, and a probe on the other side of one is weighed out.

Outside the grid, and on WebGL2-class GPUs, shading falls back to exactly what it did before:
the baked light probe volume, then the sky, then the ambient color. Nothing about a scene that
leaves `dynamic_gi` off changes at all.

It is deterministic: replaying the same frames gives the same probes and the same image, which
is what keeps the C++ and Rust builds of a game identical.

WebGL2-class GPUs have no compute shaders and build no clipmap; they stay on baked lighting.

### Reflections

```ron
environment: (reflections: true),
```

Smooth surfaces then mirror the scene: a polished floor shows the thing standing on it, a wet
road shows the car, a mirror shows the room. How they do it depends on the GPU, and the one
line above lets the engine pick:

```ron
environment: (reflections: (
    mode: Auto,          // Auto, ScreenSpace or RayTraced
    resolution: Half,    // ray traced: Half or Full — rays per pixel
    distance: 250.0,     // ray traced: how far a ray goes, in meters
    max_roughness: 0.4,  // where a surface stops taking the trace
)),
```

**`Auto`** — the default, and what plain `reflections: true` means — traces the scene itself on
a GPU with hardware ray tracing and marches the screen on one without.

#### Traced against the scene

Where the GPU can (see [GPU tiers](#gpu-tiers)), the engine builds the scene into acceleration
structures every frame and traces a ray per pixel against them. That ray meets the real
geometry, so the reflection can show what the screen cannot: what is behind the camera, what is
off the sides of the frame, what is behind the surface doing the reflecting. A mirror on a wall
shows the room behind you.

What is in the ray scene:

- every mesh within `distance` of the camera, in view or not;
- skinned characters, posed each frame — a reflected character is in the pose it is in;
- terrain, as a coarse grid per streamed tile;
- foliage layers that cast shadows, as their coarsest level of detail. Grass, sprites and
  particles stay out.

What it will not do:

- **Two bounces.** A ray that meets a mirror is shaded with the probes and the sky, not with a
  second ray, so two mirrors facing each other show one reflection and then the room.
- **Terrain's layers.** A traced hit on the ground shades as one plain rough surface: right
  about where the light goes, wrong about the colour of the grass.
- **The wind.** Reflected trees stand still.

#### Leaves and other cut-outs

A masked material — a leaf card, a chain-link fence, a grate — is alpha tested where a ray meets
it, as it is where the raster draws it: the traversal stops at each leaf the ray passes, the
shader reads the leaf's alpha, and the ray goes on through the holes. Over a canopy that is most
of what a reflection ray does. Everything that is not masked is marked opaque in the ray scene,
so a ray stops at a wall without asking the shader, and shadow rays at a traced hit stop at the
first thing that counts rather than looking for the nearest.

Where the GPU has **opacity micromaps** (DXR 1.2 on D3D12, `VK_EXT_opacity_micromap` on Vulkan:
NVIDIA's RTX 40 and 50 series do), a masked model's alpha is also baked into one: each triangle
cut into up to 4⁹ smaller ones, each marked opaque, transparent or *unknown*. The traversal goes
straight through the transparent ones and stops at the opaque ones by itself; only the unknown
ones — where the texture's edge runs through — reach the shader. The bake is conservative: it
calls a piece opaque or transparent only where every texel the alpha test could sample there
agrees, so the reflections and the probes are the same with micromaps as without (the tests hold
them to it, ray for ray). `ackee cook` bakes them into the pack beside each masked model
([Cooking and packaging](packaging.md#cooking)); a loose run bakes them as the model loads.

The traced alpha test reads a coarse level of the texture (mip 8: 8×8 texels of a 2048 atlas),
which is what it always read, and the micromap is baked from the same level; a canopy whose
leaves are smaller than that level's texels is mostly *unknown*, and gains less. It is the
graphics setting `opacity_micromaps` (on by default where the GPU has them); the game window
asks for them, and `ACKEE_OPACITY_MICROMAPS=off` refuses them for a run. On D3D12 they need the
Agility SDK and DXC 1.9 beside the game (Shader Model 6.9). Skinned and morphing masked meshes,
and masked virtual geometry, are alpha tested as before. The traced alpha test does not apply a
material's `KHR_texture_transform` (the raster does), and neither does the bake.

A frame that traces costs more than one that does not: the structures are rebuilt each frame,
and the rays are shaded. `distance` is the dial — a 60 m hall does not need the 250 m default —
and `resolution: Half` traces a ray per 2×2 pixels and denoises it back up, which is what most
scenes should use.

#### Marched across the screen

Without ray queries — and with `mode: ScreenSpace`, on any GPU — the engine traces against the
depth of the frame it is about to draw and the colours of the one before it, so what a
reflection shows is one frame old. That is what screen-space reflections always are.

The march is across the screen, a fixed number of pixels at a time, with the ray's depth
carried along it perspective-correctly; the renderer's `Reflections::steps` is how many strides a ray gets, and the stride
is whatever covers the part of it that is on screen, never less than a pixel. A stride is a hit
when the ray's depth *over* it reaches the surface in that pixel without already being more
than `thickness` behind it, and the hit is then halved back onto the surface. The first stride
is shortened by an amount that changes with the pixel and the frame, so what banding a long
stride leaves is grain, which temporal anti-aliasing takes out. The surface's normal and
roughness come from the pre-pass, normal maps included.

They are only ever part of the answer. A ray that leaves the screen, finds nothing, or points
back at the camera has nothing to show, and the surface falls back to the reflection probes and
then the sky. Where both paths are on, the traced result comes first and the screen-space one
fills the pixels it skipped.

#### Roughness

`max_roughness` is where a surface stops taking the trace and keeps only the probes' and the
sky's reflection. The screen-space trace follows a mirror direction with nothing to blur it, so
it stops early (0.4 by default). The ray-traced one samples the surface's GGX lobe and its
denoiser widens with roughness, so it carries to 0.8 whatever this says. Past that the probes
and the prefiltered sky say much the same thing for a fraction of the cost.

Ambient occlusion, if you have it on, also dims the sky's reflection in creases.

#### Keeping them still

One ray a pixel a frame is grain, and grain that changes every frame is flicker. Three things
stand between the rays and the picture.

**The denoiser** takes the traced frame and last frame's result. A ray far brighter than its
neighbours found - one sample of a lobe that happened to land on a lamp - is pulled back to
them before it can get into the history. The history is looked up where the reflection's
*image* was, which is not where the thing reflected was: the image of a lamp in a floor lies
under the floor, on the line of sight, as far past the surface as the ray went to reach the
lamp, and that point is what is reprojected. It is read through a filter, clamped to the spread
of this frame's neighbourhood so that a history that does not belong is thrown out, trusted less
the further the clamp had to move it, and blended so that bright samples move the result less
than dim ones. Then an a-trous filter runs three times at steps of one, two and four texels,
wider on rougher surfaces and on pixels with little history, stopped at edges in depth, in
normal, and in the reflection's own brightness - scaled by how grainy the neighbourhood is, so
the grain goes and a lamp's reflection keeps a lamp's shape.

**At half resolution** each traced texel stands for four pixels, and traces a different one of
them each frame. Always tracing the same one would leave every edge in a reflection stepped two
pixels at a time however long it accumulated.

**Temporal anti-aliasing** clips a pixel's history to the mean and spread of its
neighbourhood, and where reflections were traced it looks for a smooth surface's history in two
places: where the surface was, and where the reflection in it was. Walk toward a lamp's
reflection in a polished floor and the floor streams past while the image hardly moves; fetched
as floor, the image fails the clip and is thrown away for as long as you keep walking. The
reflection's history is kept only where it fits much better than the surface's.

What the content can do is most of it, all the same. A reflection ray scattered by a rough
surface has to *find* the lights, and the smaller and brighter they are the more rarely it
does: a floor of roughness 0.2 under light strips a few pixels wide and several times brighter
than white is speckle no denoiser will settle. Make what should mirror nearly a mirror, make
lights wide and let bloom do the glowing, and put everything else past `max_roughness`.

#### Seeing what the rays did

The editor's view menu has two debug views for this: **Traced reflections** shows what the rays
found on its own, and **Reflection ray distance** shows how far each one went, white at the
surface and black at `distance`. Both turn the trace on for the frame they are shown in, so you
can look at a scene without editing it first. `ACKEE_RAY_TRACING=off` runs a whole session on
the screen-space path, which is the quickest way to see what a GPU without ray queries makes of
your scene.

[`samples/showroom_rust`](samples.md) is the sample for all of this: two mirrors facing each
other, a chrome sphere between them, a robot walking past and puddles that fill and drain.

### Planar reflections

The screen can only reflect what it shows, and a probe what it was baked with. A mirror on a
wall, a polished floor in a hall, a still lake under a hillside want the scene itself, the
other way up. Give the surface's entity a **`planar_reflection`** and the renderer draws the
scene a second time each frame, from the camera's mirror image in the entity's plane, and the
surface shows it ([ADR 0153](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0153-six-things-a-game-asked-for.md)):

```ron
(
    name: Some("Mere"),
    transform: (translation: (0.0, 0.4, 0.0), scale: (60.0, 1.0, 60.0)),
    mesh: Some(Plane(uv_repeat: 1.0)),
    material: Some((base_color: (0.02, 0.03, 0.04, 1.0), metallic: 0.0, roughness: 0.05)),
    planar_reflection: Some((half_size: (0.5, 0.5))),   // before the scale: 30 m each way
),
```

The mirror is the entity's **local XZ plane, facing its local +Y**: a floor or a lake as it
stands, a wall mirror turned to face the room.

| Field | Default | What it does |
|---|---|---|
| `half_size` | `(5.0, 5.0)` | Half the mirror's width and depth along local X and Z, in metres before the entity's scale. It says when the mirror is in view, and so whether the frame draws the reflection at all; the reflection is not cut to it |
| `resolution` | `0.5` | The reflection's size as a share of the frame's, 0.1 to 1: at 0.5 it is a quarter of the pixels |
| `distance` | `0.25` | How far from the plane a surface can be and still take the reflection, in metres; it fades out over the last half. A lake's waves want more than a floor |
| `strength` | `1.0` | How much of the reflection replaces what the surface would otherwise reflect |
| `max_roughness` | `0.35` | The roughness past which a surface stops taking it, fading over the last fifth |

**What takes it.** Any surface lying in the plane, facing the way the plane faces and smooth
enough: there is no material flag. The mirror's own mesh takes it, and so does a water body or
a second mesh laid in the same plane. The reflection goes in front of the screen-space and
traced reflections in the chain, and where the mirror's view found nothing (the sky), the chain
behind it answers as before.

**What is in it.** The mirror's view is a reduced one, because the renderer's history, light
clusters and froxels belong to the one camera:

- opaque and masked meshes, skinned ones included, lit by the main light with its shadows, the
  other directional lights, the sky and the probes, toon-shaded where the scene is;
- **not** point, spot or area lights, fog or haze, ambient occlusion or contact shadows,
  anything that blends (glass, particles, water), terrain, foliage, crowds, hair or virtual
  geometry.

Nothing behind the mirror is in it: the view's near plane lies on the mirror.

**What it costs.** One more pass over the scene's opaque meshes, at `resolution` of the frame,
while a mirror is in view and the camera is in front of it; nothing otherwise. One mirror a
frame is drawn: the nearest in view. The Full tier; a WebGL2-class GPU keeps the reflections
it had.

From gameplay the settings are the engine component `PlanarReflection`
(`set_field(mirror, "PlanarReflection", "strength", 0.5)`), for a mirror that fogs over or a
lake that freezes.

### Reflection probes

A screen-space reflection can only show what is already on the screen. Indoors, what is left —
the sky — is the wrong answer: a mirror in a room should show the room. Put a reflection probe
in it:

```ron
(
    name: Some("Hall probe"),
    transform: (translation: (0.0, 2.0, 0.0)),
    reflection_probe: Some((size: (10.0, 6.0, 10.0), blend: 1.0)),
),
```

Smooth surfaces inside the box then reflect a cube map traced from the probe's position, and it
keeps up with the scene: turn the lights down and the reflections dim with them. The probe
fades out over the last `blend` metres inside its box, so walking out of one doesn't pop, and
where the probe saw nothing at all — through a window, say — the sky shows through. The fade
reaches nothing at the box's edge, so size the box to the room *and a little of its walls*,
with `blend` smaller than that margin: a box drawn exactly along the walls' faces has faded out
on every one of them. Rough surfaces read blurrier copies of the cube map, prefiltered the way
the sky's is, so a matte wall picks up a soft glow from a bright panel rather than its outline.

Probes nest: the smallest box containing a surface is the one it uses, so a small probe in a
corner overrides the big one covering the hall.

It needs `dynamic_gi: true` in the same scene, since the cube map is traced from the voxels
that setting builds. (On WebGL2-class GPUs a probe can show a cube captured ahead of time
instead: [Captured reflection probes](skies.md#captured-reflection-probes).)

Probes matter even where the GPU traces: they are what a surface rougher than `max_roughness`
reflects, and what a traced ray's *own* reflection comes from — the room inside the mirror
inside the mirror.

### Giving WebGL2-class GPUs the same light

They have none of this: no voxels, no dynamic probes, no traced reflections. What they do have is the baked
light probe volume from [Baked lighting](#baked-lighting) — so once a scene looks right with
dynamic GI, press **Bake from Dynamic GI** in the editor. It fills the scene's light probe
volumes from the probes the viewport is already tracing and writes the same files `ackee bake`
writes, in milliseconds rather than the path tracer's seconds, capturing the light that is
actually in the room rather than tracing it again.

WebGL2-class GPUs don't trace reflections at all, in either sense.

## Precipitation

Rain and snow are a field of drops around the camera, and so are sleet, hail, dust and ash
([Weather over the world](weather-map.md)). The field is fed to the renderer once a frame:

```rust
renderer.set_precipitation(Some(PrecipitationFrame {
    kind: PrecipitationKind::Rain,
    intensity: 0.6,          // 0 to 1: how many of the tier's drops fall
    wind: weather.wind_vector(),
    gust: 0.2,
    tick: weather.tick(),    // the field is placed from the tick, not the clock
    seed: weather.seed(),
}));
```

A world with a `Weather` resource does this for you, beside the wind; a world without one never
calls it. `None`, or an intensity of zero, is the whole feature off — no occlusion map, no
compute pass, no draw — and a frame drawn with it off is byte for byte the frame the same scene
drew before precipitation existed.

The field is a **lattice rather than a swarm**. Forty metres of world space (twenty-four for
snow) are tiled in all three axes with one drop per cell, and a frame draws the tile around the
camera. A drop's place is a closed form of its index, the seed and the tick, so nothing is ever
spawned: a thousand metres of camera movement leaves every drop inside the box because the box
is where the camera is standing, and drawing one tick twice draws one frame twice, which is what
a replay of a storm rests on.

**Collision is two tests.** The first is a **rain occlusion map**: a square of orthographic
depth looking straight down at the world around the camera (64 m, drawn from static geometry by
the shadow pipelines every eight frames, or at once when the camera leaves its eight-metre
cell). It gives the height of the topmost static surface under any point in the box, in one
texel fetch and whether or not the camera is looking that way — so it is the ground outside the
view, and it is also the roof: a roof *is* the topmost surface over the floor beneath it, so a
drop stops on the roof and the floor stays dry. The `RainOcclusion` debug view draws the map,
north up and east right. The second test is the pre-pass depth, which is the only one that knows
about anything that moves.

A drop that crosses a surface writes a hit — position, up and kind — into a slot of a hit
buffer. The splashes come off that buffer through an indirect draw, and
`Renderer::precipitation_hits()` reads the same records back for tools and tests. (The puddle
ripples in the next section do *not* read that buffer: it is the Full tier's and lives on the
GPU, and binding it to the forward pass would cost the Downlevel tier a slot it has not got.
Rings hashed from a metre lattice at the rain's own rate look the same and cost nothing.)

| | Full | Downlevel |
| --- | --- | --- |
| Drops at full intensity | 100,000 rain / 50,000 snow | 4,000, either |
| Stepped by | a compute pass | the CPU, from the same closed form |
| Drawn as | quads stretched along the velocity, lit by the sun and the sky | soft dots down the tier's own particle path |
| Collision | the occlusion map and the scene depth | the occlusion map only |
| Splashes and hit buffer | yes | no |
| Occlusion map | 512², read on the GPU | 256², read back to the CPU over a few frames |

Drops are alpha-blended after the opaque pass and before the temporal filter, where the
particles are, so they go out of focus, motion-blur and average into the history like anything
else at their depth.

**Three things bound how much of the frame a storm can cover**, which is what keeps a gale from
closing over the image as a grey sheet: a rain streak is capped at **0.35 m and 40 px**, a drop
fades out over the far half of its box (a pixel's cone holds more drops the further along it one
looks, and each of them covers less of the pixel — the first grows faster, so an even field is
thickest at its far edge), and a drop's opacity comes down with its speed, because a streak is
one drop's light spread over a longer smear. All three are per drop and in the vertex stage;
snow, which neither stretches nor blows that hard, takes none of them.

At 1080p with 100,000 drops on an RTX 4070 the three passes cost about **0.1 ms** together:
0.016 ms for the simulation, 0.08 ms for the draw, and 0.003 ms amortised for the occlusion map
— against the milliseconds the phase budgets for it.

## Surface state

Rain does not stop at the drops. It darkens the pavement, fills the hollows, and — when it is
cold enough to be snow — lies on everything that faces up until something walks through it. That
is the **surface state**: one picture of the ground around the camera that the forward shader
and the terrain shader both read.

What is in the picture is decided on the CPU, a fixed tick at a time, by
`ackee_engine::surface::SurfaceGrid` — 256 cells of 2 m around the camera, each advanced from
the cooked sky-exposure map, the weather and the drying. See the terrain chapter for that half.
What the renderer does is upload a window of it and shade from it:

```rust
let image = grid.pack(camera, grid.extent(), ackee_render::SURFACE_RESOLUTION);
renderer.set_surface_state(Some(ackee_render::SurfaceStateFrame {
    origin: image.origin,
    cell_size: image.cell_size,
    resolution: image.resolution,
    rgba: &image.rgba,
    exposure: &grid.pack_exposure(&image),
    detail: &image.detail,   // empty unless the weather has a `surfaces` section
    deep: &image.deep,
    version: grid.hash(),
}));
```

A world with a `SurfaceGrid` does this for you in `feed_surface_state`, beside the wind and the
precipitation; a world without one feeds `None`. `None` is the whole feature off — every shader
tests the window's width before it reads a texel — and a frame drawn with it off is byte for
byte the frame the same scene drew before there was any surface state.

### The texture

One `Rgba8Unorm` array texture, 256 × 256, four layers, a megabyte, allocated with the
renderer and zero until a scene feeds it:

| Channel | What it is |
| --- | --- |
| layer 0 R | wetness, 0 to 1 |
| layer 0 G | snow depth over `MAX_SNOW_DEPTH` (0.5 m) |
| layer 0 B | how far the snow has been trodden down, 0 to 1 |
| layer 0 A | the cooked puddle mask: how much of a hollow this is |
| layer 1 R | the cooked sky exposure, for `DebugView::SkyExposure` alone |
| layer 2 | open-sky snow (R), mud's ruts (G) and the top of the static world in sixteen bits (B and A) |
| layer 3 R | the deep snow's surface, over 2 m, a quarter of a metre a texel |

The last two stay zero unless the weather's [`surfaces` section](weather-map.md#surfaces) asks for
mud, snow on meshes, drifts or deep snow.

256 and not the 1024 the roadmap guessed at, because 256 is the grid's own window: a finer
texture would carry sixteen copies of every 2 m cell and no more information. The detail that
keeps a wet edge from reading as 2 m blocks is made in the shader instead, as value noise at
about three metres and — on the Full tier — two thirds of a metre, which moves the *edge* of a
wet patch or a snow line about while leaving fully wet and fully dry alone.

The window slides with the camera, snapped to whole texels so that it does not swim, and is
packed every fourth frame or whenever it has moved a texel. The upload happens only where the
version — the grid's own hash — has changed, so a still scene in settled weather uploads nothing
at all.

### Where it is bound

The Downlevel tier is promised sixteen sampled textures a fragment stage and was spending every
one of them, so this feature had to free one before it could take one. It did: the tier's
cluster lists were two integer textures, one of offsets and counts and one of light indices, and
a cluster's offset is its index times a fixed stride and needed no table at all. The count now
rides in the high sixteen bits of the first slot of each run, the two textures are one, and the
surface state is bound in the slot that freed. `crates/ackee_render/tests/binding_budget.rs`
counts it.

- **Frame group, binding 31**, fragment stage, both tiers. This is what `shade_lit` and the
  terrain's fragment stage read.
- **Terrain group, binding 10**, *vertex* stage only. The terrain's shadow and motion passes
  bind a light's or a view's uniform at group 0 rather than the frame's, and all three passes
  have to put a vertex in the same place, so the depression is read from the terrain's own group
  and applied inside `terrain_point`. Declared to the vertex stage alone, so it costs the
  fragment budget nothing.

The window itself — corner, metres a texel, texels across — rides in the frame uniform's
`surface` and in the terrain uniform's, with no buffer of its own.

### Wet surfaces

Where the grid says a texel is wet, a material that takes the weather is:

- **darker**, by `albedo *= mix(1, 1 - 0.5 * porosity, wetness)` — the water fills the pores and
  what goes in does not come back out. `porosity` is per material (`MaterialDesc::porosity`,
  half by default): half is stone, brick, concrete, soil and cloth; zero is glass and painted
  metal, which take the gloss without the darkening. Terrain is half, always.
- **glossier**, `roughness → min(roughness, 0.1)`, because what the eye sees is the water's
  surface and not the material's.
- **reflecting as water does**, F0 moved toward 0.02 rather than a dielectric's 0.04.
- **a little flatter**, the shading normal pulled a third of the way back to the geometry's: a
  film fills the grain it lies in.

A material opts out with `weather: false` — an interior floor, a prop in a cellar — and
everything that is not `Lit` opts out whatever it says: skin, an eye, teeth and hair are shaded
as what they are.

There is no separate "under the roof" test in the shader. The grid has already made that
decision from the sky-exposure map, cell by cell, so a doorway is a hard edge in the texture and
the shading follows it.

### Puddles

The A channel is the cook's hollow mask. How far up the hollow the water has come rises with the
wetness: `level = smoothstep(1 - wetness, 1, mask)`, so a shower wets the ground and a downpour
fills it. Where the water stands the surface becomes flat water — almost no diffuse, roughness
0.02, F0 0.02 — with a normal made of

- two waves scrolling along the frame's wind, their amplitude rising with the wind speed and
  never quite reaching zero, and
- on the Full tier, the rings the rain is leaving: one drop a metre cell, its phase hashed from
  the cell, expanding and fading at a rate that rises with the intensity, nine cells deep so
  that every ring which can reach a pixel does.

What the water *shows* is not computed here at all. Lowering the roughness and the F0 is enough:
the existing specular path finds the reflection through whichever of the ray-traced reflections
(Phase 16), the screen-space trace (Phase 13), the reflection probes or the sky the scene has
turned on. `a_puddle_reflects_a_red_cube` in `crates/ackee_render/tests/surface_state.rs` checks
that through the screen-space trace.

### Snow

The G channel is depth over half a metre. What is drawn from it is a **virtual layer** — not one
of the terrain's eight painted layers, and not a material of its own — blended over whatever the
surface already was:

```
cover = shape(depth, noise) × smoothstep(0.5, 0.9, n.y) × (1 - 0.35 × track)
```

`n.y` is the *geometry* normal, so a sixty-degree face, whose normal's Y is exactly a half, keeps
none of it and flat ground keeps all of it. Snow is albedo 0.85, roughness 0.6, no metal, and a
normal rounded seven tenths of the way to straight up, because snow takes the shape of a drift
rather than of the thing it is on. Over that go two terms that are light the snow *adds*:

- a **wrap**, `(n·l + 0.5) / 1.5`, for the light that goes into the crystals and comes back out
  past the terminator. Without it a snowfield reads as white plastic.
- **sparkle** (the Full tier's), a facet per couple of centimetres hashed to a tilt and lit as a
  mirror, on three cells in a hundred. Seeded by the lattice, so it does not crawl with the
  camera and two runs of a frame agree.

The same overlay reaches meshes, foliage and a character's shoulders, because they all shade
through `shade_lit`.

### Tracks

The B channel is how far the snow has been pressed down; the depth in metres is
`track × snow × 0.5`. On terrain the **vertex stage** lowers the ground by it, inside
`terrain_point`, so the forward, shadow and motion passes agree and two levels of detail that
share an edge still put its vertices in the same place. It is read with `textureLoad` and
filtered by hand, for the reason the heights are: a Downlevel vertex stage cannot sample a
texture. On a mesh there is no vertex to lower, so the snow's normal is tilted by the gradient of
the depression instead — four taps a texel apart — which is what gives a footprint an edge.

Refilling them is the grid's business and not the renderer's.

### Debug views

- **Sky exposure** — the cooked map: white under open sky, black under a solid roof, deep blue
  outside the window. A barn floor that goes wet is a barn missing from here.
- **Wetness** — wetness in red, snow in green and white, standing water in blue, with the same
  noise the shading uses, so what is shown is what is shaded.

### Per tier and what it costs

| | Full | Downlevel |
| --- | --- | --- |
| Texture | 256², four layers, `Rgba8Unorm` | the same one |
| Read at | 2 m, a texel | 4 m, blocks of two texels |
| Fine noise | two octaves, 2.9 m and 0.7 m | one, 2.9 m |
| Wet, puddles, snow, tracks | yes | yes |
| Puddle ripples | wind waves and rain rings | wind waves |
| Snow sparkle | yes | no — white and matte |
| Terrain vertex depression | yes | yes (`textureLoad`, as the heights are) |

### What it does not do

Two refinements were considered and left out on purpose, both for the same reason — the
Downlevel tier's sixteen sampled textures.

- **The runtime rain-occlusion map is not read here.** A texel whose occlusion depth is above
  the ground is under something, and could be dried at the pixel rather than at the cell, which
  would sharpen a doorway from the grid's metre to the map's. The map is bound in the
  precipitation passes' own group; reaching it from the forward pass means another sampled
  texture, and there is not one. It matters less than it sounds: the grid's exposure is already
  per metre cell and comes from the *cooked* map, which sees roofs the runtime one (64 m around
  the camera) does not.
- **The pre-pass does not know about the weather.** `motion.wesl` writes the material's own
  normal and roughness, not the weathered ones, so the screen-space trace aims its rays with the
  ground's normal rather than the water's, and ambient occlusion and contact shadows see the
  surface under the puddle. The trace is not gated on that roughness, so a puddle still reflects;
  what it loses is the ripples' contribution to *where* each ray goes. Fixing it means the
  surface state in the pre-pass's group as well, which is a binding the pre-pass has but a change
  to four more shaders. A frame drawn [deferred](#the-deferred-pipeline) has no such gap: its
  reflections read the G-buffer after the weather is on it.

At 1080p on an RTX 4070 (Vulkan), with the whole screen covered by a floor that is wet, snowy
and puddled at once — every branch of `weather_surface` taken in every pixel — the forward pass
goes from **0.267 ms to 0.360 ms** on the Full tier and from **0.163 ms to 0.225 ms** on the
Downlevel one. So the surface state costs about **0.09 ms** and **0.06 ms**, against the 0.5 ms
the phase budgets for it. A real frame pays less: most pixels are not all three at once, and
half of them are usually sky and walls.

The CPU's share is the pack, which walks 65,536 texels of the grid every fourth frame, and the
upload, a quarter of a megabyte on those frames and nothing on the others.
`cargo test -p ackee_render --test surface_state -- --ignored --nocapture` re-takes the GPU
numbers.


## Fog

Fog is not a fade to grey in the distance. Fog is the light that scatters *towards* the eye from
places the eye is not looking at, which is why fog gives you a shaft through a window and a cone
under a lamp, and why a function of the pixel's own depth cannot.

Set it in the scene's `environment`:

```ron
environment: (fog: (
    density: 0.045,            // per world unit, at `height`. 0 is no fog
    height: 1.2,               // the height the density is quoted at
    falloff: 0.22,             // how fast it thins going up, per world unit
    albedo: (1.0, 0.94, 0.86), // what it scatters: white for vapour, brown for dust
    anisotropy: 0.55,          // how forward it scatters, 0 to just under 1
)),
```

`anisotropy` is why headlights glare and why the fog around a lamp is brightest *behind* it:
real fog scatters mildly forward, and at zero it would scatter evenly and look like smoke.

A hundredth of a unit of density is a light haze over a hundred metres. A tenth is a room you
cannot see across.

On Full-tier GPUs the fog is a volume: the frustum is cut into froxels out to 200 m, the sun is
injected through the shadow cascades, every lamp through its own shadows, and the result is
integrated along the view. That is where the shafts come from — a column between the sun and the
terrace shadows the *air*, not only the floor. It applies to opaque surfaces, transparent ones,
particles and the sky alike. The grid is 160 × 90 × 64 froxels, and half that each way on a phone
or a tablet.

Spot lights are the exception. A froxel is ten pixels across at 1600 x 900, too coarse for the
edge of a narrow cone -- a lighthouse's, a torch's -- which it would draw as a staircase of
squares. So every spot light in the fog has its shaft worked out per pixel instead: where each
view ray enters and leaves the cone, and the light scattered along that stretch through the same
air, shadow map and fog. A shaft is a clean cone at any distance out to the light's range, with
edges as soft as its `inner_angle` and `outer_angle` make them. It is added over everything the
scene drew, so glass or smoke in front of a beam does not dim it.

There is no count to watch. Every spot light the frame shades (up to the 4,096 of the light
budget) whose cone the camera can see, with fog along it, is a shaft, and a compute pass lists
for each 32-pixel tile of the screen the ones whose cones reach the scene there: a pixel pays
only for the shafts in its tile, so a street of a hundred lamps costs a pixel the two or three it
looks through, and one lamp more off to the side costs it nothing. A tile holds every shaft a
frame can have on a desktop GPU; on one whose storage bindings are small enough that a tile's
list fills, the brightest at the camera are kept, and a light the viewer carries — a flashlight
— always. Where a pixel looks through more than eight shafts at once they share the 128
samples eight would take (never fewer than four each), so a dense grid of lamps costs what it
must and not sixteen times over. `Renderer::fog_beams` says how many shafts the last frame drew.
A shaft fades in over the first few of its lamp's radii, where a real lens is not the point the
inverse square assumes, and over the first two metres of a light the camera carries: without
that, a flashlight's first metres of fog were brighter than the tunnel it lit and filled the
lower middle of the view.
[ADR 0061](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0061-a-shaft-for-every-spot-light.md)
has the numbers.

The volume keeps nine tenths of each froxel from the frame before, which is what hides the
jitter that hides the grid. That history is clamped to what the froxels around it hold this
frame, so a lamp that moves, turns or goes out takes its glow with it rather than leaving a
trail; where it arrives, the rim of its glow fades in over a few frames.

WebGL2-class GPUs get analytic height fog with a single scattering term for the sun: the same
fog with no shadows in it. No shafts, and a lamp lights no cone.

A lamp over a wet street leaves the reflection of its bulb in it, not a disc of its own: see
[toon shading](#toon-shading-and-outlines).

### Fog volumes

A box or sphere of thicker, or differently coloured, air:

```ron
(
    name: Some("Steam"),
    transform: (translation: (0.0, 1.0, -4.0)),
    fog_volume: Some((
        shape: Box(size: (6.0, 3.0, 6.0)),
        blend: 0.8,     // world units to fade up over, in from the edge
        fog: (density: 0.08, albedo: (0.95, 0.95, 1.0), anisotropy: 0.2),
    )),
),
```

A volume **adds** to whatever fog is already there rather than replacing it, so two overlapping
volumes are a question with an answer and the scene's own fog keeps applying underneath. To
*thin* the fog somewhere — indoors, say — use a [render volume](#volumes-and-profiles) with a
`fog` override instead, which is a setting rather than a quantity of stuff.

Pick **Fog** in the editor's view menu to see the in-scattered light on its own, with nothing of
the surfaces in it, and **Fog froxels** to see what the fog has taken out of what is behind it.

`density: 0.0` takes the fog passes out of the frame entirely, so a scene that does not ask for
fog costs nothing for it.

## Toon shading and outlines

A cel-shaded game wants two things from the renderer that a physical one does not: light cut
into a few flat bands rather than rolled across a surface, and ink along the silhouettes. Both
are scene-wide switches in the `environment`, and both are off by default — a scene that says
nothing renders exactly the frame it always did.

```ron
environment: (
    toon: Some((
        bands: 3,                       // steps from the unlit side to full light
        softness: 0.05,                 // how wide an edge between two bands is
        shadow_tint: (0.55, 0.6, 0.8),  // the colour the side a light misses keeps
        shadow_floor: 0.3,              // how much of the light that side keeps
        rim: 0.25,                      // a thin warm rim at the silhouette
        rim_color: (1.0, 0.85, 0.7),
        specular: 0.5,                  // one hard highlight, brighter the smoother
        specular_size: 0.12,
    )),
    outline: Some((
        thickness: 1.6,                 // pixels at 1080 lines; other heights scale it
        color: (0.09, 0.07, 0.08),      // the ink, as the screen shows it (sRGB)
        depth_threshold: 0.1,
        normal_threshold: 0.3,
        fade_start: 35.0,               // metres: the lines thin out here...
        fade_end: 60.0,                 // ...and are gone here
    )),
),
```

Every field has the default shown, so `toon: Some(())` and `outline: Some(())` are the look
with nothing tuned.

### The bands

Toon shading changes the direct light, one light at a time. How squarely a light meets the
surface — n·l — is cut into `bands` steps, the first just past the terminator where a painter
puts the core shadow and the rest spread evenly up to full light, each edge `softness` wide. The
shadow is a step of its own on top: where the sun's shadow falls, the surface takes the darkest
band whatever its n·l, and the shadow's edge is as soft as the bands' (`softness: 0` gives hard
shadows too). That holds however low the sun is: a street at golden hour takes the long shadows
of the buildings and cars on it. The one place a shadow is let go of is where a rounded,
smooth-shaded surface turns away from the light, just short of its terminator: there the
triangles it is made of shadow each other in steps, and the darkest band paints the core shadow
instead. The darkest band is not black: the sun and the other directional lights leave
`shadow_tint × shadow_floor` of themselves there, a cool painted shadow side, before the sky's
light is added. Lamps do not — a lamp's unlit side is the ambient light alone, or it would
glow through the wall it is behind — and a lamp's falloff with distance stays smooth, so a pool
of lamplight is banded by how it meets a surface and not in rings.

The **ambient light** — the sky, the probes, the dynamic GI and the reflections — is left as it
is: it is already soft, and flattening it is what makes a toon scene look like flat colour
rather than paint. The **rim** is a thin band of `rim_color` along the silhouette, strongest on
the side the sun is on and in the light; it is only drawn where the geometry curves away, so a
floor seen at a grazing angle does not light up. The **specular** of the sun and the other
directional lights is one hard-edged highlight in place of the lobe, scaled by the square of the
surface's smoothness: a painted plank at roughness 0.85 has next to none, and wet stone or brass
has one. A lamp's is the physical lobe of its bulb instead: the painted highlight is sized for
the sun, about fifteen degrees across in reflection whatever lights it, and under a street lamp a
few metres up that is a bright disc a metre wide on a wet road, the same for every lamp. The
bulb's own reflection is as big as the bulb and spreads as the surface roughens. Metals keep a
little over half their colour in the bands, so a brass lamp is brass-coloured and not a black
mirror.

It applies to every lit material on every path — meshes, skinned characters, meshlets, virtual
geometry, masked and transparent surfaces, foliage and terrain — on both tiers. Skin, eyes,
teeth and hair keep their own shading. Rect and disc lights keep their physical shading too: a
shape of light has no one direction to band. Weather, surface state, decals, fog and haze all go
on working, because they change the surface or the air and not the light model.

A material that should stay physical in a toon scene — a screen, a lamp's glass — says so:

```ron
material: Some((base_color: (0.2, 0.25, 0.3, 1.0), toon: Some(false))),
```

`None`, the default, follows the scene.

### The ink

Outlines are a pass of their own over the opaque scene: after the opaque surfaces and the sky,
and before anything that blends over them — transparent surfaces, sprites, particles, the rain
and the hair. Those are drawn over the ink, so glass, smoke, a flame or a spore cloud in front of
a wall covers the wall's lines exactly as much as it covers the wall. It is still before the
temporal filter, so TAA and the upscalers resolve the ink the way they resolve every other edge,
and an upscaler takes it as part of the surface it is drawn on. It reads the depth and normal
pre-pass (asking for the pre-pass turns it on, as ambient occlusion does) and inks two kinds of
edge:

- **Silhouettes**, where the depth jumps. They are found on the inverse depth, which a
  perspective projection keeps linear across the screen: on any plane its second difference is
  zero, so a floor running away at a grazing angle is never an edge, however fast its depth
  changes. The jump is measured relative to the nearer surface, so a line is as likely at 50 m as
  at 5, and the sky counts as infinitely far, so everything against it is outlined.
  `depth_threshold` is how big a relative jump counts.
- **Creases**, where the normal turns one way across a pixel and not the other — the edge of a
  box, the line where a wall meets the ground. A sphere's limb turns as fast as any edge but
  evenly, and is not a crease. `normal_threshold` is one minus the cosine of the fold that
  counts (0.3 is about 45°).

A line narrower than two pixels goes on the near side of a silhouette first — the object's own
edge, where a painter's line sits — so a thin line is ink rather than a grey smear.

The pre-pass holds opaque surfaces only, so only they are inked: a transparent surface, a
particle or a strand of hair has no line of its own. And since whatever blends is drawn over the
ink, the part of a line wider than a pixel that lies on the far side of a silhouette is covered
by smoke between the object and what is behind it, as that background is — at the default
thickness the line is mostly on the object's own side and keeps its weight.

The ink's `color` is what the screen shows: the exposure (the metered one where the scene is
metered), the white balance and the tonemapper are undone for it each frame, so it stays the
same near-black in a bright noon and a dim interior. The grade after the curve is not undone —
a grade is a look, and the ink takes it like everything else. The line then goes through the
same fog and haze as the surface it is drawn on and fades out between `fade_start` and
`fade_end`, so a street in the fog loses its lines with its colours.

`outline: None` takes the pass out of the frame graph, and its pipeline is not built until the
first frame that draws outlines. It is off in the debug views and under an orthographic camera.
At 1080p it is a single full-screen pass of nine to seventeen depth reads and a few normal reads
a pixel; the WebGL2-class tier draws it the same way.

### Per volume, and from gameplay

Both can be overridden in a [render volume](#volumes-and-profiles), with the three states every
effect has — `toon: Some(Off)` draws a gallery physically inside a toon scene, and
`toon: Some(On((bands: 2)))` changes the look there. Where both sides have it the numbers blend
and the band count switches halfway.

A player's options menu turns them off and on with `set_graphics("toon", 0.0 or 1.0)` and
`set_graphics("outline", ...)` ([Gameplay API](gameplay-api.md)); back on is the scene's own
settings.

## Hair

Hair is not a surface, so it is not shaded as one and is not drawn with the rest of the frame. A
groom is a `.ackhair` file of **guide strands** and the numbers the **child strands** around them
are grown from; `Renderer::upload_groom` reads it, resamples every guide to eight points, grows
the children from an integer hash of their indices (so two uploads give the same hair), and
builds a card mesh over the guides so that every groom has a far level of detail without an
artist having made one. An entity wears one through a `HairRenderer`: which groom, how it is
shaded (`HairMaterial`), how it moves (`HairPhysics`), what it is rooted to (`HairRoot`), the
capsules it collides with, and a `seed` that tells one head of a crowd from the next -- it
offsets the solver's gust and the noise each strand is given, so thirty copies of one groom do
not all blow on the same beat. Zero is the seed everything has, and changes nothing.

**Where the root is.** A groom's points are in the **character's space**, which is what
[the side-car page](reference/character-sidecars.md) specifies and what every `.ackhair` in the
repository holds: a bob is a ring of points at head height, not a ring around the origin. So the
matrix that puts a groom where the pose has taken it is the head joint's **skinning matrix** --
the joint's global times its inverse bind, which is exactly what the renderer already has in the
character's palette.

`HairRoot::Joint { index, bind_global }` is `palette[index] * bind_global`, where `bind_global`
is whatever takes the groom's own points into the character's bind space: the identity for a
side-car groom, and that joint's bind-space global for a groom authored around the joint. Handing
in the joint's bind global while the points are already in the character's space adds the joint's
height and rotation a second time, and leaves the bob floating above the head.

`HairRoot::JointOf { entity, index, bind_global }` is the same against *another* entity's palette
and model matrix. A character wears several grooms and a groom is a component, so the grooms sit
on child entities; this is what lets each of them ride the character's head with nothing rewritten
per tick. `HairRoot::Transform` is the matrix said outright, for hair on something that is not
skinned and for an engine that would rather work it out itself.

**Strands, on the Full tier.** A compute pass grows the guides and their stored child offsets
into points, with last frame's position beside each one; a second pass draws each strand as a
camera-facing ribbon. A fibre is eighty microns across and a pixel is a third of a millimetre at
arm's length, so a ribbon thinner than a pixel is drawn one pixel wide with proportionally lower
coverage -- the same hair over more of the pixel, and an alpha that is a smooth function of
distance rather than something that flickers under the temporal filter. The ribbons go into a
**weighted, blended order-independent transparency** pair of targets and are resolved over the
lit frame before anti-aliasing and before the lens, so hair is part of what the filter averages
and goes out of focus with everything at its depth. Nothing is sorted; a hundred thousand fibres
have no order worth finding.

**Shading** is Marschner's three lobes -- light off the surface (R), through the fibre (TT), and
through, off the back and out again (TRT) -- each a Gaussian in the half angle shifted by the
cuticle tilt, which is what puts the primary and secondary highlights in different places along
a strand. On top of them is a local stand-in for multiple scattering, without which a blonde
groom is a dark groom with highlights on it. What an artist sets:

| Parameter | Default | What it does |
| --- | --- | --- |
| `root_colour`, `tip_colour` | the groom's own | Linear colour at the scalp and at the tip. |
| `cuticle_tilt` | -7.5° | The scale tilt. It separates the two highlights; measurements put it between -5 and -10. |
| `longitudinal_roughness` | 7.5° | The width of the primary lobe. TT is half as wide, TRT twice. |
| `azimuthal_roughness` | 0.3 | How far round the fibre the secondary highlight is smeared. |
| `ior` | 1.55 | Keratin's index of refraction. |
| `specular` | 1.0 | How strongly the three lobes count. |
| `scatter`, `scatter_depth` | 1.0, 1.4 | The multiple-scattering term, and how many fibres the light is assumed to have crossed. |
| `self_shadow` | 1.6 | How opaque the groom is to its own shadow. |
| `width_scale`, `card_width` | 1.0, 1.15 | Strand widths, and how wide a generated card is against the guides it stands for. |
| `lod_cards`, `lod_strands` | 140, 260 px | The groom's bounding sphere on screen, in pixels of its diameter, between which strands give way to cards: below `lod_cards` it is all cards and above `lod_strands` all strands. Measured against the height the frame is rendered at, so the same head at the same distance is worth strands at 4K and cards on a phone. |

**Self-shadow** is a pair of **deep opacity maps** from the main light: the front-most hair, then
four layers of coverage accumulated behind it, so a point's transmittance is a lookup rather than
a march. Only the guides are drawn into them, each standing for the clump of children around it:
the light does not care which fibre of a clump it went through, only how much hair was in the
way. `HairSettings` turns it off, sets the map's resolution and sets how thick a layer is.

**Cards, on both tiers.** A card is a ribbon over a guide, several clumps wide, with its coverage
from a generated strand-alpha texture; it is expanded around its centre line exactly as a strand
is, so the two agree on the silhouette as well as on the colour. Cards are a cutout resolved by
the temporal filter -- the dither is ordered and advances with the filter's own jitter phase, so
eight frames average to the alpha rather than to noise. They are the far level of detail
everywhere and the whole of hair on a WebGL2-class device, which has neither the compute pass
that grows the strands nor the storage buffer it writes into. `GroomData::cards` replaces the
generated mesh with an authored one.

**Physics.** The Full tier steps the guides itself, in a compute pass of extended
position-based dynamics: a distance constraint on every segment, a second across every other
point so a strand cannot fold onto itself, a pull back towards the groomed shape, gravity,
damping, wind and capsule collision with friction. `Renderer::step_hair(delta)` advances it by a
fixed step rather than by however long a frame took. Where a game needs a simulation it can hash
into its report -- and on the Downlevel tier, which has no compute pass -- the engine steps
`ackee_anim::xpbd::StrandSim` on the CPU and hands the world-space points in through
`HairRenderer::guides`; the renderer takes them as given and touches nothing, so two runs of one
list are the same frame byte for byte. Eyebrows, lashes and beards set `simulate: false` and hold
their groomed shape.

A hundred thousand strands over a head at 1080p, with self-shadow and the simulation running,
cost about 3 ms on an RTX 4070; `cargo run --release -p ackee_render --example hair` prints the
breakdown. A scene with no grooms in it adds no passes at all.

## Cloth

A cape is not a new kind of geometry. It is an ordinary mesh whose vertices carry a **cloth
paint** weight -- glTF's `_CLOTH` channel, written by the Blender add-on -- where zero pins a
vertex to wherever skinning puts it and one lets the simulation have it. An entity wears one
through a `ClothRenderer` beside its `MeshRenderer` or `SkinnedMeshRenderer`: `part` says which
primitive of the model is the garment (`None` is the entity's own mesh, `Some(i)` is `MeshParts`
entry `i`), `params` says what it is made of, `capsules` are the ragdoll's in model space, and
`wind` is in metres a second in world space.

**What upload builds.** A painted mesh is welded by position into **particles**: a UV seam is
two render vertices at one place, and simulating them separately opens the seam on the first
step, so the particles are the distinct positions and every render vertex is scattered back from
one of them. Over the welded triangles come distance constraints on the edges and bending
constraints between the opposite corners of the two triangles sharing an edge -- built in exactly
the order `ackee_anim::xpbd::ClothSim` builds them, because that simulation is what the compute
one is checked against. Then the constraints are **graph-coloured**: no two constraints of one
colour share a particle. `Renderer::cloth_particles(mesh)` hands the whole of it out, and
`ackee_render::build_cloth(&MeshData)` builds it without a device at all.

**The solve, on the Full tier**, is one compute dispatch a garment, immediately after the
skinning pass and before anything that draws. It reads the skinned pose out of the posed copy the
skinning pass just wrote, integrates the painted particles under gravity, damping and wind, sweeps
the constraints colour by colour, holds each particle within `paint × max_distance` of its skinned
position, pushes it out of the capsules with friction, rebuilds area-weighted normals from the
result and writes the lot back into the same posed copy. From there nothing else in the renderer
has to know what cloth is: the forward pass draws the copy, the shadow cascades draw it again,
the ray scene is refitted over it, and the motion vectors come out of the kept positions the
dispatch also overwrote.

One dispatch, and one *workgroup* -- which is the whole design. Extended position-based dynamics
(Macklin, Müller and Chentanez, 2016) converges because each correction is seen by the next, and
a thread per constraint would have two threads writing one particle and losing one of the two
corrections. A colour is a conflict-free parallel sweep and a barrier between colours puts the
ordering back, and a workgroup is the only scope a barrier has. A cape of two thousand vertices
colours into about a dozen sweeps and costs well under the 0.5 ms the portrait budgets it;
`cargo run --release -p ackee_render --example cloth` prints the breakdown.

| Parameter | Default | What it does |
| --- | --- | --- |
| `stiffness`, `bending` | 0.9, 0.2 | Compliance, not force: 1 is rigid and each step down is ten times softer. |
| `max_distance` | 0.15 m | How far a fully painted vertex may stray from its skinned position. Infinity is a free-standing flag. |
| `damping`, `gravity` | 0.6, -9.81 m/s² | What a particle keeps of its speed per second, and what pulls on it. |
| `substeps`, `iterations` | 2, 4 | The fixed step is divided into substeps; each sweeps the colours this many times. |
| `collision_margin`, `friction` | 4 mm, 0.5 | The gap kept from a capsule, and how much sliding is lost where it touches. |
| `wind`, `seed` | 1.0, 0 | How hard the wind pushes, and what its gust is drawn from. |
| `self_collision`, `self_collision_distance` | off, 1 cm | Coarse self-collision through a spatial hash. Off by default: it is the expensive half of the solve. |
| `teleport_distance` | 0.5 m | Further than this in one step and the cloth is put back where skinning has it, at rest. |

`blend` fades the simulation out for a level of detail or a cut-scene: 0 draws exactly the
skinned mesh, byte for byte, and costs nothing. `reset: true` for one frame does by hand what a
teleport does by itself. `Renderer::step_cloth(delta)` advances the solve by a fixed step rather
than by however long a frame took, and `Renderer::step_simulations(delta)` does that for hair and
cloth together.

**The deterministic path.** Where a game needs a simulation it can hash into its report -- and on
the Downlevel tier, which has neither a compute pass nor an arena to pose into -- the engine steps
`ackee_anim::xpbd::ClothSim` on the CPU and hands the world-space particle positions in through
`ClothRenderer::positions`, one per welded particle in `cloth_particles` order. The renderer takes
them as given, rebuilds the normals around them and writes them into a vertex buffer of that
entity's own, which the draw binds instead of the mesh's. Supplied positions beat the renderer's
own solve on both tiers, so a replay draws the same frame everywhere. A CPU-stepped garment is
capped at 2,000 particles; past that the renderer says so once and draws the mesh skinned.

A scene with no painted mesh in it adds no pass at all.

## Ambient occlusion and anti-aliasing

Both are off by default and set in the scene's `environment`:

```ron
environment: (ambient_occlusion: Some((radius: 0.5, intensity: 1.0)), anti_aliasing: Taa),
```

**Ambient occlusion** darkens the ambient light (from the sky, the light probes or the main
light's ambient color) where surfaces meet and in creases, within `radius` meters. Direct light
from lights and shadows isn't affected, and neither are transparent surfaces. Full-tier GPUs use
GTAO, WebGL2-class GPUs a cheaper SSAO; both run at half resolution.

**Anti-aliasing** smooths jagged edges:
- `Fxaa` blurs edges in the final image. It is cheap and a little soft.
- `Taa` moves the camera by a fraction of a pixel every frame and blends each frame with the
  previous ones, following moving objects, animated characters and the camera. It smooths edges
  and shimmering best; very fast motion can look soft for a few frames.
- `Fsr` and `Dlss` do what TAA does from a frame drawn *below* the window's size, and
  reconstruct the window's size from it: AMD's FSR on any GPU, NVIDIA's DLSS on an RTX GPU
  where its libraries are installed. With `upscaler_quality: Native` they draw at the window's
  size and are anti-aliasing alone. See [Upscaling and frame generation](upscaling.md).

## Post-processing

What happens to the light after it leaves the scene, in the order it happens in.

### Depth of field and motion blur

Both come from the camera's [`physical` section](#a-physical-camera), and both are off by
default:

```ron
environment: (
    depth_of_field: Some((max_radius: 18.0, samples: 32)),   // pixels at the frame's height
    motion_blur: Some((shutter: 0.6, samples: 16, max_pixels: 96.0)),
),
```

Depth of field is the lens's own blur, and *where* the focus plane is comes from the camera's
`focus_distance` rather than from here — this says only how far the blur is allowed to go and
how finely it is gathered. A point at twice the focus distance blurs by what the aperture and
the focal length say it should, which is what makes a focus pull look like one.

`shutter` is how much of the frame the shutter is open for. One is a full shutter: a thing
moving a hundred pixels a frame smears a hundred pixels.

Pick **Circle of confusion** in the editor's view menu to see what is in focus — warm behind the
plane, cool in front of it, black at it — and **Velocity** to see what is moving.

### Bloom

```ron
environment: (bloom_threshold: 1.6, bloom_intensity: 0.22),
```

Emissive materials, additive particles and bright sprites above the threshold glow.

### The exposure, the curve and the grade

After the exposure ([Cameras](#exposure)) comes the display-referred tail, and the order matters:
tonemap, then grade, then the film effects, then dither. A lift applies to the *picture*, not to
scene light, and a lookup table is written against display values — so neither means anything
before the curve.

```ron
environment: (grading: (
    tonemapper: AgX,            // Aces (default), AgX, Neutral or Clamp
    temperature: 6900.0,        // the light being corrected for: above 6500 cools the image
    tint: 0.0,                  // green and magenta, which a temperature cannot reach
    contrast: 1.04,
    saturation: 1.06,
    lift: (0.0, 0.0, 0.0),      // the shadows, the midtones and the highlights, as colours
    gamma: (1.0, 1.0, 1.0),
    gain: (1.0, 1.0, 1.0),
    vignette: 0.0,
    chromatic_aberration: 0.0,  // pixels at 1080p, at the edge of the frame
    grain: 0.0,
    dither: true,               // a banded gradient becomes a smooth one
    lut: Some("grades/warm.cube"),   // applied last
)),
```

| Tonemapper | What it does |
|---|---|
| `Aces` (default) | The filmic fit Ackee has always used, unchanged |
| `AgX` | Desaturates towards white instead of hue-shifting, so a bright blue light stays blue |
| `Neutral` | The Khronos PBR neutral curve: leaves in-gamut colours where they are |
| `Clamp` | No curve at all, which is what a 2D game wants. `tonemapping: false` is the same thing |

Every default here is a no-op: a scene with no `grading` section renders byte for byte what it
rendered before there was one.

## Cinematic capture

The player renders what fits in sixteen milliseconds. `ackee render` renders what a replay is
worth:

```sh
ackee render my_game --replay walk.ron --frames 240 --out frames/ \
    --size 3840x2160 --samples 16
```

No window, no frame budget, and none of the temporal filtering a game leans on to hide what it
could not afford. Each output frame is accumulated from `--samples` sub-frames; every sub-frame
is a real step of the simulation, of a fraction of the frame's own step, jittered inside its
pixel. Averaging them is both the anti-aliasing and the motion blur, because a shutter open for
the whole frame *is* several steps of it averaged together.

The accumulation is in linear light. Averaging the eight-bit values a frame is stored as would
put a bright fringe along every edge.

At `--samples 1` the capture places no jitter and takes the frame's own step, so it is the frame
the player's `--screenshot` would have given, byte for byte. Nothing in it reads a clock: two
runs of the same replay write the same files.

The loop is the player's: `ackee render` starts `ackee_player` with `--capture frames/
--capture-samples 4` and the replay, and the player takes the same options directly.

`--exr half` (or `float`) also writes an OpenEXR beside each PNG, read back before the post
chain so it holds the scene's linear light, with depth, normal, motion and object-id passes
when `--passes` asks for them ([The movie render](sequences.md#the-movie-render)).

## The deferred pipeline

The renderer is clustered forward: every opaque surface is lit where it is drawn, in one long
material shader ([ADR 0017](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0017-clustered-forward-shading.md)).
On the Full tier a project, a camera or a player can choose a second, **deferred** opaque path
instead ([ADR 0069](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0069-a-deferred-pipeline-beside-the-forward-one.md)):
the surfaces are written to a G-buffer over the pre-pass's depth, the decals and the weather are
applied over it, and one compute pass lights every pixel through the same cluster lists and the
same lighting functions. Everything around the opaque scene is shared: the pre-pass, the
shadows, GI, reflections, the sky, what blends, the post chain and the UI.

### Choosing it

The first of these that says wins:

1. the `render_pipeline` graphics setting: `ctx.set_graphics("render_pipeline", 1.0)` for
   deferred, `0.0` for forward, `f32::NAN` to hand the choice back;
2. the active camera's `pipeline` (`camera: Some((pipeline: Some(Deferred)))` in a scene, or
   `Camera::pipeline` in code);
3. the project's `[render]` section, copied into `game.toml` by `ackee package`:

   ```toml
   [render]
   pipeline = "deferred"   # "forward" is the default
   ```

   `ACKEE_RENDER_PIPELINE=deferred` goes over it for one run, and `ackee parity --pipeline
   deferred` runs the parity table that way;
4. forward.

`render_pipeline_active` (read only) is what the last frame drew with, and
`render_pipeline_available_deferred` is whether this machine can draw deferred at all (the Full
tier). The editor's scene view has a Forward / Deferred / Project toggle beside its view menu,
and MCP's `render.pipeline` reads and sets it; `render.stats` names the pipeline and what the
deferred one drew.

A frame that asks for deferred and cannot take it draws forward, for itself alone, and says why
in `render.stats` and the Problems panel: the Downlevel tier (which draws forward only), a debug
view (the debug views draw forward in either pipeline), an orthographic camera, hair or virtual
geometry in the frame, a morphing draw on the vertex path, or Ray Reconstruction.

### What it draws, and what it draws forward

The G-buffer is 24 bytes a pixel: base colour and the material's occlusion; the shading normal
(every normal map, detail normal, skin pore and wrinkle) with its roughness; the geometry normal;
metallic and the dielectric specular; the shading model (Standard, Toon, Skin, Eye, Unlit), the
material's slot, the snow; three parameters per model (a clearcoat, toon's facet lean and rim
curvature, skin's specular occlusion, the eye's scatter weight, the translucency); and the
emissive light. The screen-space and ray-traced reflections run after the decals and the weather
are applied to it and read its normals, so a puddle's ripples and a decal's dents show in them
(`ACKEE_DEFERRED_PREPASS_NORMALS=1` gives them the pre-pass's normals instead, for comparing).
Toon shading survives the trip because the two terms that need screen
derivatives are worked out in the G-buffer pass, where the derivatives are.

A material the G-buffer cannot carry is drawn by the forward shader after the lighting, over
the same depth, and is listed in the Problems panel and `render.stats` with the reason:
anisotropy, transmission and volume, iridescence, a sheen map, and the eye's tearline and
occlusion shells. Everything that blends draws as it always has. The opaque paths that have no
G-buffer entry point yet (the terrain, foliage, vertex-animation crowds and impostors) are drawn
forward inside deferred the same way, so a deferred frame never loses a surface. Everything is
drawn over the pre-pass's depth, as `depth_reuse` draws a forward frame, so a single-sided surface
seen from behind is drawn rather than seen through: give such a mesh both faces, or keep forward.

### The G-buffer's debug views

In a frame drawn deferred, the view menu's *G-buffer (deferred)* entries, `Renderer::
set_gbuffer_view` and MCP's `render.debug_view` show a channel in place of the lit frame: base
colour, shading normal, geometry normal, roughness, metallic, specular, shading model, material
slot, emissive and occlusion.

### When to use it

Forward is the default. Deferred is for many lights over dense geometry, where forward runs its
lighting loop inside a long material shader for every fragment its depth test lets through: on
the engine's night-city stand-in with 2,000 lights at 1080p its G-buffer, decal and lighting
passes take a quarter of forward's forward pass, and the villa at 4K is 13% faster. A forward
frame that reuses the pre-pass's depth (`depth_reuse`) shades each pixel once too, and there the
two cost the same. The measurements are in `docs/perf.md` (*The deferred pipeline*).

## GPU tiers

The renderer sorts GPUs into two tiers:
- **Full:** compute shaders and storage buffers. Desktop Vulkan, Metal and D3D12, and WebGPU.
- **Downlevel:** WebGL2-class devices: the GL backend, and a GPU short of what Full needs (32
  sampled textures a shader stage, cube map arrays), such as the iOS Simulator's.

A phone or tablet takes its tier the same way, and starts on a lighter set of settings
([Presets, heat and battery](mobile.md#presets-heat-and-battery)); every iPhone and iPad from the
A13 on runs Full.

Both tiers share materials, the sky, baked light probes and anti-aliasing, and differ in limits
and techniques: point and spot lights shaded per frame (4096 vs 170), shadow cascades (4 vs 2),
shadowed spot and point lights (8 vs 2) and ambient occlusion (GTAO vs a cheaper SSAO). The
[Limits](limits.md) page lists every limit of both tiers in one table. Both cull
meshes outside the camera's view and draw many copies of the same mesh and material in one
instanced draw (`Renderer::stats()` reports the counts). Full keeps per-object data in one storage buffer and uses
indirect draws, and culls and draws static geometry one meshlet at a time on the GPU
([GPU-driven rendering](gpu-driven.md)); Downlevel uploads it in chunks of 128 objects. GPUs that can't render to 32-bit
float textures (some WebGL2 devices, Mesa's llvmpipe) get ambient occlusion and TAA too, with the
pre-pass depth packed into 8-bit channels. The player logs the tier at startup. To see what a
Downlevel device renders on a desktop GPU:

```sh
ACKEE_RENDER_TIER=downlevel ackee run my_game
```

### Blendshapes on the Downlevel tier

A morphing mesh is normally posed once a frame in a compute pass: every shape the file carries
is applied, into a copy of the mesh, and what the raster passes draw is an ordinary mesh. A
WebGL2-class device has no compute pass and no storage buffer to read a delta table with, so it
applies the shapes in the vertex shader instead — and so does the Full tier whenever GPU
skinning is off (`ACKEE_GPU_SKINNING=off`) or the geometry arena has no room left for a copy.

**Eight shapes reach a draw**, chosen each frame from `MorphWeights` by absolute weight, largest
first, ties to the lower index. An ARKit face at rest drives two or three and a talking one
rarely more than six, so eight is usually every shape that is doing anything; a face driven
harder than that loses its smallest contributions rather than its expression. The choice is made
per draw, not per character, because a head and its eyelashes carry different target lists.

The deltas are a per-mesh `Rgba16Float` texture read with `textureLoad`: a column per vertex some
shape moves, a slot per shape, two texels a pair — the position delta and the normal delta.
Tangent deltas are not carried on this path; the fragment stage re-orthogonalises the tangent
against the shaded normal, which is where most of a tangent delta would have gone anyway. Half
precision costs about a twenty-thousandth of each delta, which on a jaw dropping two centimetres
is a few microns.

What this does not change: a mesh with no shapes draws exactly as it did, through exactly the
pipelines it did. Morphing meshes get pipeline variants of their own, built the first frame one
is drawn this way, and a bind group of their own — the delta texture rides with the joint
palette in group 3, because four bind groups is all a Downlevel device promises and the forward
pass already binds all four. Supplied cloth is unaffected: a garment whose vertices an engine
writes itself is drawn as written, shapes and all already in it. The coloured shadow layer (a
Full-tier feature) tints from the neutral shape.

### Hardware ray tracing

Ray tracing is not a third tier. It is a capability *on top of* Full, the way compressed
textures are: a GPU either has it or it doesn't, and every feature that uses it says what it
does without it.

Today it turns on [traced reflections](#traced-against-the-scene) and lets the dynamic GI
probes meet triangles instead of voxels, which is both more accurate and cheaper than building
the voxels. Where it is off, reflections march the screen and the probes march the clipmap, and
a scene renders either way with no change to it.

The editor's status bar says which: the adapter's name, the tier, and `RT` where the GPU traces.
To run a session as though it did not:

```sh
ACKEE_RAY_TRACING=off ackee run my_game
```

**Which GPUs.** A desktop card with hardware ray tracing traces on both Vulkan and D3D12, and an
Apple GPU that reports ray queries traces on Metal ([macOS, iPhone and
iPad](macos.md#metal-on-apple-silicon)). The mobile presets turn traced reflections off.

D3D12 has one catch worth knowing about: ray queries are Shader Model 6.5, and wgpu compiles
HLSL with FXC — which stops at Shader Model 5.1 — unless DXC is there to be found. So on D3D12 a
card that has the hardware reports the capability *missing* until you give it a compiler.

The compiler is two files, `dxcompiler.dll` and `dxil.dll`. The renderer looks for them itself
and hands the pair it finds to wgpu by path, in this order: **beside the executable**, where a
packaged game has them; the directory **`ACKEE_DXC_DIR`** names; and **the Windows SDK's**
redistributables (`Windows Kits\10\Redist\D3D\x64`), which a developer's machine has and a
player's does not. Nothing needs to be on `PATH`. (wgpu's own default would load whatever
`dxcompiler.dll` the DLL search turned up, and take FXC without a word where there was none.)
`WGPU_DX12_COMPILER` still overrides the choice, and `ACKEE_DXC=off` compiles with FXC as a
machine without DXC would. **`ackee package` copies them into the game for you** when the
Ackee you package with has them, so a shipped game traces on D3D12 the same way the editor
does. `ackee package` says which way it went:

```
run it:  dist/my_game/my_game.exe
  with the D3D12 shader compiler (dxcompiler.dll, dxil.dll)
```

and tells you when a game that asked for reflections is going out without one.

**Both files or neither.** `dxcompiler.dll` compiles the shader and `dxil.dll` signs it, and
D3D12 refuses an unsigned shader on any machine without Windows Developer Mode. Your machine
probably has Developer Mode on, so shipping the compiler alone appears to work everywhere you
test it and fails everywhere it lands.

**Where they come from.** `scripts/fetch-dxc.ps1` takes them from Microsoft's DirectX Shader
Compiler redistributable package on NuGet (`Microsoft.Direct3D.DXC`, DXC 1.9 at a pinned
version), or with `-Source Sdk` from the Windows SDK, whose DXC is 1.8:

```sh
pwsh scripts/fetch-dxc.ps1 -Destination target/release
```

DXC 1.9 compiles Shader Model 6.9, which D3D12 reaches with the Agility SDK beside it (below);
with 1.8 the ceiling is 6.8. The NuGet package applies the LLVM licence to both files and
builds them for x64, x86 and arm64; the Windows SDK lists both by name as redistributable with
a Classic Windows application, for x64 and x86 only. Either way the script writes a
`DXC-LICENSE.txt` next to them, with the terms of the source it took, that `ackee package`
carries into the game. Not from the
[DirectXShaderCompiler releases](https://github.com/microsoft/DirectXShaderCompiler/releases)
on GitHub, whose licence has no distributable-code grant and forbids redistribution.

When ray tracing is off on a card that looks like it should trace, the log says what is
missing — once for the compiler, and once each for ray tracing and for mesh shaders, which are
Shader Model 6.5 too and fall back to the compute cull without it:

```
WARN ackee_render::backend: D3D12 has no DXC: ray tracing and mesh shaders are off (...)
  reason="no DXC (dxcompiler.dll and dxil.dll) beside the executable, in ACKEE_DXC_DIR or ..."
INFO ackee_render::renderer: ray tracing is off; reflections take the screen-space path
  reason="the D3D12 backend needs DXC for Shader Model 6.5: ..."
INFO ackee_render::renderer: mesh shaders are off; meshlets take the compute cull
```

With it, the log says which one it took and where from:

```
INFO ackee_render::backend: D3D12 compiles with DXC dir=C:\...\my_game from="beside the executable"
```

Vulkan needs none of this. The engine asks the adapter rather than checking a list of backends,
so nothing here is a special case.

A virtual model is traced as its proxy, a centimetre from what the raster draws, except on an
NVIDIA GPU with RTX Mega Geometry on Vulkan, where the windowed player traces its full-detail
clusters instead; [Virtual geometry](virtual-geometry.md#ray-tracing-the-full-detail-rtx-mega-geometry)
has the details and the `mega_geometry` setting.

### DLSS

NVIDIA's DLSS is one more capability of the same kind: the Full tier, an NVIDIA RTX GPU on D3D12
or Vulkan, and NVIDIA's libraries beside the executable. Without it, a scene that asks for DLSS
draws with FSR. [Setting up DLSS](upscaling.md#setting-up-dlss) is the DXC story again with
other files, and [Ray Reconstruction](upscaling.md#ray-reconstruction) is where it and ray
tracing meet.

### Direct3D 12 and Vulkan

On Windows the renderer runs on either API, with the same features on both: ray-traced
reflections and probes, mesh shaders, bindless materials, DLSS and FSR. A game chooses in
`ackee.toml`:

```toml
[window]
backend = "auto"   # or "vulkan" or "dx12"
```

Off Windows `auto` takes what the system has, Metal on macOS and iOS and Vulkan on Linux, and
`dx12` is taken as `auto` with a warning.

`auto` is Vulkan on Windows. That is a measured choice, recorded in
[ADR 0066](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0066-direct3d-12-as-a-first-class-backend.md):
D3D12 draws the same frames (every renderer test and parity sample passes on it, and its
screenshots are within SSIM 0.997 of Vulkan's, with every run report identical) and is no faster
once running (3% cheaper on the villa's GPU frame, a sixth dearer in the storm's forward pass, the
same on Fogbound's Main Street). Its first start on a machine is far slower — half a minute or more
for the villa's first frame — because wgpu compiles every pipeline's HLSL with DXC. A player can
still pick either from the game's options ([The GPU backend](gameplay-api.md#the-gpu-backend)), from
the next start.

**DXC's output is kept between runs.** Ackee's patched wgpu-hal stores what DXC compiled, so only
the first start on a machine pays for it: later starts compile nothing and draw the same frames
byte for byte ([ADR 0076](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0076-the-engines-own-changes-to-wgpu-hal.md)).
The cache lives beside the pipeline cache, in `%LOCALAPPDATA%\ackee\pipelines\<game title>\dxc`
for a game's player and `...\pipelines\editor\dxc` for the editor; an entry is keyed by the HLSL,
every compiler flag and the DXC build itself, so a changed shader or another DXC compiles again,
and a damaged file is noticed and replaced. `ACKEE_DXC_CACHE_DIR` puts it elsewhere and
`ACKEE_DXC_CACHE=off` turns it off. The log says where it is:

```
INFO ackee_render::backend: D3D12 keeps DXC's output across runs dir=C:\Users\...\dxc
```

**The pipelines are built on the worker pool.** Most of a renderer's start is its pipelines --
on Vulkan the driver compiling them, on a first D3D12 start DXC -- and the renderer builds them on
every core rather than one after another, collected in the order a single thread would build
them, so the same pipelines draw the same frames whichever thread made which. On an RTX 4070
with a six-core CPU the villa's renderer builds in 1.4 s rather than 5.2 s on Vulkan, and on a
first D3D12 start in 9 s rather than 15. The log says how long it took:

```
INFO ackee_render::renderer: renderer built ms="1401.8" parallel=true threads=11
```

`ACKEE_PARALLEL_PIPELINES=off` builds them on one thread, which is only for comparing the two.

If the backend asked for will not come up — no adapter, a driver that refuses the device — the
window falls back to the other one and then to GL, and the log says why:

```
WARN ackee_render::backend: D3D12 did not come up; trying Vulkan reason=...
INFO ackee_render::renderer: the window renders on asked="dx12" backend=Vulkan (D3D12 did not come up: ...)
```

`WGPU_BACKEND=dx12` (or `vulkan`, `gl`) overrides every choice for one process, and is how the
editor, `--screenshot` runs and parity are pointed at a backend: they do not read `[window]
backend`, so none of their output changes with it. The editor's status bar names the backend in
use.

**What D3D12 needs beside the game.** DXC, above, for ray tracing and mesh shaders, which
`ackee package` copies in. And optionally the **Agility SDK**, Microsoft's newer D3D12 runtime
shipped in a `D3D12\` folder beside the game, for Shader Model 6.9 and DXR 1.2's opacity
micromaps ([Leaves and other cut-outs](#leaves-and-other-cut-outs)); [Cooking and
packaging](packaging.md) says how it gets there. Without it the game runs on the runtime Windows
has.

**What the hardware has.** The log's `renderer initialized` line ends with what the driver
reports underneath wgpu — on D3D12 the feature level, shader model, raytracing, variable-rate
shading, mesh shader and sampler feedback tiers; on Vulkan the equivalent extensions — and the MCP
server's `render.stats` returns the same as `native`. On an RTX 4070 both backends report the
DirectX 12 Ultimate feature set. It is information only: no feature switches on it, and the
DirectX 12 Ultimate logo is Microsoft's, used only under a licence from Microsoft.

### The startup splash

Building the pipelines is most of a cold start, and it all happens before the game's first frame.
On a slow GPU, on a first D3D12 start, or on the first start after a driver update has emptied the
pipeline cache, that can take many seconds. A window that shows nothing for that long looks hung.
`[window.splash]` puts a picture, a line saying what is happening and a progress bar on the
window for that time:

```toml
[window.splash]
image = "../my_assets/ui/splash.png"   # relative to ackee.toml, inside the scene's directory
background = "#1f2a17"
track = "#3b4a2c"
fill = "#f2d88b"
progress_end = 1.0
text = "Preparing shaders..."          # a key in the game's string tables
font = "../my_assets/fonts/Title.ttf"  # found as the image is
text_color = "#f2d88b"
```

**The line is in the player's language.** `text` is a key in the game's string tables
(`strings/<locale>.ron`, as [Accessibility and localisation](accessibility.md) has them), looked up before any
gameplay runs. Its language is `core.locale` or `--locale` where one is given. Otherwise it is
the language gameplay last switched to on this machine, which the engine keeps in
`last_locale.txt` beside the saves, so a player who picked a language in the game's options sees
the splash in it. Failing both, it is Steam's `-language` or the system's. A key no table has is
shown as written. The text is drawn in `font`, then in the `[ui.locale_fonts]` for that language,
then in the `[ui] fonts`, a character at a time, so a game's fallbacks for scripts its own font
lacks cover the splash too.

The window shows it from the moment the GPU device is up. The bar moves on as each group of
pipelines is built, and the picture stays on screen until the game's first frame replaces it,
through the startup scene's spawn and the first `on_begin_play` too. Creating the device comes
before that and is not covered: from a fraction of a second to about two on a desktop GPU.

The pipelines build on a thread of their own, and the splash is presented from it, so the
window's own thread goes on answering the system meanwhile, with or without a splash. A
window that stops answering is one a desktop offers to close, and iOS ends a game whose main
thread stops answering for long enough.

The splash is drawn on the CPU and copied into the swapchain image, so it needs no pipeline of
its own, and it costs a few milliseconds a step. A surface that takes no copies, or an HDR one,
shows the background colour alone. Only the windowed player shows it. Headless runs, replays,
screenshots, parity and the editor never do, so none of their output changes.

**Carrying it on in the game.** A game that does more loading over its first frames can draw
the same picture with its UI and fill the rest of the bar itself, so the two read as one screen.
Set `progress_end` to the share of the bar the engine's start should fill. The layout is fixed,
in fractions of the window (`ackee_render::splash`):

- the background covers the window;
- the image keeps its aspect and is as large as fits in 60% of the width and 50% of the height,
  centred across at 44% of the height;
- the bar is 36% of the width and 1.2% of the height, centred across, with its top at 80% of the
  height. Its track is drawn in full and its fill from the left;
- the text is 3.2% of the height (its font's em), centred across, with its baseline 2.2% of the
  height above the bar's top.

Within a UI that is 720 units tall, those are the same fractions of `ui_screen_size()`.

### DirectX 12 Ultimate, feature by feature

What each part of the feature set does in Ackee, on each backend, and what a GPU without it
draws instead. "RTX" is NVIDIA's GeForce RTX 2000 series and later, "RDNA 2" AMD's Radeon
RX 6000 series and later; an RX 5000 (RDNA 1) has neither ray tracing nor mesh shaders and takes
every fallback, and still draws the same scene.

| Feature | What it does here | Vulkan | D3D12 | Without it |
|---|---|---|---|---|
| Inline ray queries (DXR 1.1) | [Traced reflections](#traced-against-the-scene), DDGI's probe rays | yes | with DXC | screen-space reflections, the voxel clipmap |
| Mesh shaders | Meshlets ([GPU-driven](gpu-driven.md)) and [virtual geometry](virtual-geometry.md)'s raster, 2–2.3× faster than the vertex raster and byte-identical to it | yes | with DXC | the compute cull, the vertex raster |
| Opacity micromaps (DXR 1.2) | [Leaves and other cut-outs](#leaves-and-other-cut-outs) traced without most alpha tests | where the driver has `VK_EXT_opacity_micromap` | raytracing tier 1.2 with DXC 1.9 and the Agility SDK 1.619 | the per-hit alpha test, the same answer |
| Texture streaming | [Texture streaming](texture-streaming.md), from a portable feedback pass | yes | yes | every level resident (`texture_budget_mb = 0`) |
| Sampler feedback | — measured as the source of streaming's feedback, slower than the portable pass and less exact; not used | — | — | — |
| Variable-rate shading | — deferred; planned as Phase 28f | — | — | full rate |
| Shader execution reordering | — not now ([ADR 0075](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0075-shader-execution-reordering-not-now.md)): it needs ray-tracing pipelines, and every traced pass here is an inline query | — | — | — |
| DLSS, Ray Reconstruction, Frame Generation | [Upscaling](upscaling.md) on an RTX GPU, recorded into the frame on both backends | yes | yes | FSR 3 |

**When something is off that should not be,** the editor's **Problems** panel says so under
*This GPU*: each feature the renderer draws without, and why — most often "the D3D12 backend
needs DXC for Shader Model 6.5" — the same reasons the log gives once at startup
(`Renderer::features_off`).

## Editing engine shaders

When you run a debug build from an Ackee source checkout with hot reload on (`ackee run`, the
editor), the renderer loads its shaders from `crates/ackee_render/src/shaders` and rebuilds when a
file changes. Point `ACKEE_SHADER_DIR` at another directory with the same layout to use that
instead. If an edit doesn't compile, the log shows the error and the previous shaders keep
running.

The shaders are WESL, which is WGSL with imports and conditions, so they can share code and
branch per tier:

```wgsl
import package::common::lighting::{light_contribution, shadow_factor};
@if(TIER_FULL) import package::common::probes::ProbeFrame;
```

[Shaders](shaders.md) has the rest.

## Further reading

Why the renderer is built the way it is, including what was tried and did not work:

- [ADR 0003](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0003-wgpu-renderer.md) and
  [ADR 0015](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0015-render-graph-and-tiers.md) — wgpu, the frame graph and the two
  tiers.
- [ADR 0037](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0037-render-volumes-and-profiles.md) — why a profile holds overrides
  rather than values, and why an effect needs three states and not two.
- [ADR 0038](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0038-physical-camera.md) — the one constant that ties the renderer's
  kilolux to a real luminance, and why the meter never reads back.
- [ADR 0039](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0039-post-and-material-extensions.md) — why the display-referred tail
  has that order, and why eight optional layers are uniform flags rather than 256 pipelines.
- [ADR 0040](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0040-atmosphere-and-volumetrics.md) — why the sky is computed on both
  tiers, and the sampler wrap that quietly halved the midday light.
- [ADR 0047](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0047-temporal-upscalers.md) — why the frame changes size at one pass,
  and what runs on each side of it.
- [ADR 0053](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0053-toon-shading-and-outlines.md) — why the bands are cut
  per light and the ink is found on the inverse depth, and why it goes in between the opaque
  scene and what blends over it, before the temporal filter.
- [ADR 0054](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0054-spot-light-beams-and-fog-history-clamp.md) — why a spot
  light's shaft is drawn per pixel rather than through the froxels, and why the fog's history is
  clamped.
- [ADR 0061](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0061-a-shaft-for-every-spot-light.md) — why every spot light
  in the fog is a shaft, how the screen's tiles list them, and why a lamp's toon highlight and the
  aerial perspective under a floor changed with them.
- [ADR 0062](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0062-a-visibility-switch.md) — why a game can
  switch a part of its level off, what it hides, and why the tier is readable by name.
- [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md) — what the samples measure.
- [The samples](samples.md) — `villa_rust` and `villa_cpp` are the scene most of this chapter
  describes.
