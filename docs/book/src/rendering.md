# 3D rendering

The renderer uses [wgpu](https://wgpu.rs), running on DirectX 12 or Vulkan. Each frame culls
the scene, sorts point and spot lights into clusters, renders shadow maps, optionally a depth
and motion pre-pass with ambient occlusion, then the scene into an HDR target, then TAA, bloom,
tonemapping and FXAA, and finally the [UI](ui.md).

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

`double_sided: true` draws back faces too, shaded as if they faced the camera. glTF files map
`OPAQUE`, `MASK` and `BLEND` to `Lit`, `Masked` and `Transparent`. `normal_scale` and
`occlusion_strength` (both default 1) scale the normal and occlusion maps.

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

## Cameras

```ron
camera: Some((fov_degrees: 60.0, near: 0.1, far: 500.0, clear_color: (0.36, 0.52, 0.72, 1.0))),
```

The first entity with a camera renders the scene. Place it with the transform (`look_at` is
handy) and move it from gameplay code, like the demo's `CameraFollow`.

## Lights

Light values use physical units, with the kilolux as the renderer's unit of illuminance.

**Directional lights** (suns) shine along the entity's forward direction (-Z), so rotate the
entity to aim them. `intensity` is illuminance in kilolux: 1 is an overcast day.

```ron
directional_light: Some((color: (1.0, 0.95, 0.85), intensity: 1.1, ambient: (0.16, 0.19, 0.25), shadows: true)),
```

Up to four light a scene. The main one, the first with `shadows` (or else the first), casts
cascaded [shadows](#shadows) and gives the ambient light (unless a [sky](#sky-and-image-based-lighting)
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

Point and spot lights fall off with the square of the distance, as real lights do, so a light
1 m away is four times as bright as the same light 2 m away. Lights whose range doesn't reach
into the view are skipped. Ackee sorts lights into a grid of cells across the view (clustered
shading), so each pixel only considers the lights near it: Full-tier GPUs shade up to 4096 point
and spot lights a frame, WebGL2-class GPUs up to 256 (the nearest to the camera when there are
more).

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

### Sky and image-based lighting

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

### The voxel clipmap

Baked probes cannot follow a door opening or the sun moving, so the Full tier is growing
lighting that updates while the game runs. The first piece is in: every frame that asks for it,
the engine turns the scene around the camera into voxels, which the lighting passes can trace
far more cheaply than triangles.

Three grids of 64 x 64 x 64 voxels sit around the camera, each four times coarser and four
times wider than the last: 16, 64 and 256 meters across by default. Each voxel keeps the albedo
and the normal of a surface passing through it, and then the light leaving it — the sun through
its shadows, every lamp in range, and whatever the material emits. Nothing traces that light
yet, so nothing changes in your scene.

Pick **Voxels** in the editor's view menu to see it: the renderer marches a ray per pixel
through the clipmap and draws the light in the voxel it meets, tinted by the grid it came from
— red for the finest, then green and blue — which shows the scene the lighting will trace, how
it is lit, and where each grid ends. Turn the sun down and the view darkens with it. The
clipmap is only built while something needs it, so choosing another view costs nothing again.

The ground is in it too, straight from the terrain's height samples, holes and painted layers.

Three things it leaves out for now: characters and other skinned meshes aren't voxelized, grass
and trees aren't either, and a surface's color comes from its material's base color (or a
terrain layer's), not from its texture.

### Probes that follow the light

Above the clipmap sits a grid of probes, two nested boxes of 16 x 8 x 16 of them around the
camera, a metre apart in the finer one. Each probe traces 128 rays through the voxels and keeps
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

A frame that traces costs more than one that does not: the structures are rebuilt each frame,
and the rays are shaded. `distance` is the dial — a 60 m hall does not need the 250 m default —
and `resolution: Half` traces a ray per 2×2 pixels and denoises it back up, which is what most
scenes should use.

#### Marched across the screen

Without ray queries — and with `mode: ScreenSpace`, on any GPU — the engine traces against the
depth of the frame it is about to draw and the colours of the one before it, so what a
reflection shows is one frame old. That is what screen-space reflections always are.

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

#### Seeing what the rays did

The editor's view menu has two debug views for this: **Traced reflections** shows what the rays
found on its own, and **Reflection ray distance** shows how far each one went, white at the
surface and black at `distance`. Both turn the trace on for the frame they are shown in, so you
can look at a scene without editing it first. `ACKEE_RAY_TRACING=off` runs a whole session on
the screen-space path, which is the quickest way to see what a GPU without ray queries makes of
your scene.

[`samples/showroom_rust`](samples.md) is the sample for all of this: two mirrors facing each
other, a chrome sphere between them, a robot walking past and puddles that fill and drain.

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
where the probe saw nothing at all — through a window, say — the sky shows through.

Probes nest: the smallest box containing a surface is the one it uses, so a small probe in a
corner overrides the big one covering the hall.

It needs `dynamic_gi: true` in the same scene, since the cube map is traced from the voxels
that setting builds.

Probes matter even where the GPU traces: they are what a surface rougher than `max_roughness`
reflects, and what a traced ray's *own* reflection comes from — the room inside the mirror
inside the mirror.

### Giving WebGL2-class GPUs the same light

They have none of this: no voxels, no probes, no reflections. What they do have is the baked
light probe volume from [Baked lighting](#baked-lighting) — so once a scene looks right with
dynamic GI, press **Bake from Dynamic GI** in the editor. It fills the scene's light probe
volumes from the probes the viewport is already tracing and writes the same files `ackee bake`
writes, in milliseconds rather than the path tracer's seconds, capturing the light that is
actually in the room rather than tracing it again.

WebGL2-class GPUs don't trace reflections at all, in either sense.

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

## Post-processing

Set in the scene's `environment` ([Scenes](scenes.md#environment)): `exposure`,
`bloom_threshold`, `bloom_intensity` and `tonemapping`. Emissive materials, additive particles
and bright sprites above the threshold glow.

## GPU tiers

The renderer sorts GPUs into two tiers:
- **Full:** compute shaders and storage buffers. Desktop Vulkan, Metal and D3D12, and WebGPU.
- **Downlevel:** WebGL2-class devices.

Both tiers share materials, the sky, baked light probes and anti-aliasing, and differ in limits
and techniques: point and spot lights shaded per frame (4096 vs 256), shadow cascades (4 vs 2),
shadowed spot and point lights (8 vs 2) and ambient occlusion (GTAO vs a cheaper SSAO). Both cull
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

**Which GPUs.** A desktop card with hardware ray tracing traces on both Vulkan and D3D12. There
is no Metal implementation yet.

D3D12 has one catch worth knowing about: ray queries are Shader Model 6.5, and wgpu compiles
HLSL with FXC — which stops at Shader Model 5.1 — unless DXC is there to be found. So on D3D12 a
card that has the hardware reports the capability *missing* until you give it a compiler.

The compiler is two files, `dxcompiler.dll` and `dxil.dll`, which live next to the executable;
wgpu finds them there by itself. **`ackee package` copies them into the game for you** when the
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

**Where they come from.** `scripts/fetch-dxc.ps1` copies them out of the Windows SDK:

```sh
pwsh scripts/fetch-dxc.ps1 -Destination target/release
```

Not from the [DirectXShaderCompiler releases](https://github.com/microsoft/DirectXShaderCompiler/releases)
on GitHub, whose licence has no distributable-code grant and forbids redistribution. The
Windows SDK lists both files by name as redistributable with a Classic Windows application,
for x64 and x86 — not arm64, so Windows on ARM takes the screen-space path — and the script
writes a `DXC-LICENSE.txt` next to them that `ackee package` carries into the game.

When ray tracing is off on a card that looks like it should trace, the log says what is
missing:

```
INFO ackee_render::renderer: ray tracing is off; reflections take the screen-space path
  reason="the D3D12 backend needs DXC for Shader Model 6.5: ..."
```

Vulkan needs none of this. The engine asks the adapter rather than checking a list of backends,
so nothing here is a special case.

## Editing engine shaders

When you run a debug build from an Ackee source checkout with hot reload on (`ackee run`, the
editor), the renderer loads its WGSL from `crates/ackee_render/src/shaders` and rebuilds when a
file changes. Point `ACKEE_SHADER_DIR` at another directory with the same layout to use that
instead. If an edit doesn't compile, the log shows the error and the previous shaders keep
running.

Shaders can share code and branch per tier:

```wgsl
#include "common/object.wgsl"

#ifdef TIER_FULL
// storage-buffer path
#else
// uniform-buffer path
#endif
```
