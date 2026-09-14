# 3D rendering

The renderer uses [wgpu](https://wgpu.rs), running on DirectX 12 or Vulkan. Each frame renders
a shadow map, then the scene into an HDR target, then bloom and tonemapping, and finally the
[UI](ui.md).

## Meshes

```ron
mesh: Some(Cube),                               // side 1
mesh: Some(Sphere),                             // radius 0.5
mesh: Some(Plane(uv_repeat: 10.0)),             // side 1, in the XZ plane
mesh: Some(Capsule(radius: 0.4, half_height: 0.5)),
mesh: Some(Gltf("models/robot.gltf")),          // .gltf or .glb
```

glTF files bring their own texture maps (base color, normal, metallic-roughness, occlusion and
emissive), tangents and a second UV set. When a file has no tangents, the importer generates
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

- A map the scene doesn't name comes from the glTF file, if the mesh has one. The scene's
  factors (`base_color`, `metallic`, `roughness`, `emissive`) always apply, so set `metallic`,
  `roughness` and `emissive` to 1 when the maps carry the values.
- Occlusion darkens only ambient light, not the sun.
- Color and emissive maps are sRGB; normal, metallic-roughness and occlusion maps are linear.
- Material textures get a full mip chain when they load (built on the CPU, averaging color in
  linear light) and are sampled with trilinear, 16× anisotropic filtering where the GPU
  supports it. Sprite and UI images keep a single level.

## Cameras

```ron
camera: Some((fov_degrees: 60.0, near: 0.1, far: 500.0, clear_color: (0.36, 0.52, 0.72, 1.0))),
```

The first entity with a camera renders the scene. Place it with the transform (`look_at` is
handy) and move it from gameplay code, like the demo's `CameraFollow`.

## Lights

One directional light (the sun) with PCF shadows:

```ron
directional_light: Some((color: (1.0, 0.95, 0.85), intensity: 1.1, ambient: (0.16, 0.19, 0.25), shadows: true)),
```

The light shines along the entity's forward direction (-Z), so rotate the entity to aim it.

## Post-processing

Set in the scene's `environment` ([Scenes](scenes.md#environment)): `exposure`,
`bloom_threshold`, `bloom_intensity` and `tonemapping`. Emissive materials, additive particles
and bright sprites above the threshold glow.

## GPU tiers

The renderer sorts GPUs into two tiers:
- **Full:** compute shaders and storage buffers. Desktop Vulkan, Metal and D3D12, and WebGPU.
- **Downlevel:** WebGL2-class devices.

Today both tiers draw the same image; later features (clustered lights, GPU particles) say what
they do on each. The player logs the tier at startup. To see what a Downlevel device renders on
a desktop GPU:

```sh
ACKEE_RENDER_TIER=downlevel ackee run my_game
```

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
