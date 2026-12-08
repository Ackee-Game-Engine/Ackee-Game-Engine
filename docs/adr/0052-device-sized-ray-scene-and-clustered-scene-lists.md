# ADR 0052: A ray scene as large as the device, and decals and fog volumes in the light grid

- **Status:** Accepted
- **Date:** 2026-09-24

## Context
Phase 25 replaces the scene-wide sizes chosen early with what the device can do.
[ADR 0051](0051-runtime-palettes-skin-sections-and-twelve-influences.md) is the characters' half;
this record is the scene's.

The ray scene ([ADR 0033](0033-ray-scene.md)) kept **65,536** TLAS instances and dropped the rest
in handle order, and its bindless table held **4,096** textures, past which a material quietly lost
its maps in reflections. Neither is a limit of an RTX 4070, which reports 2²⁴ instances and a
million binding-array elements on both Vulkan and D3D12. Four fixed caps a large level meets —
**16 decals, 8 reflection probes, 16 fog volumes and 8 photometric profiles** — were each a
uniform array walked whole by every pixel that could see one.

## Decision

### The TLAS budget is the device's, the nearest kept past it
The budget is `max_tlas_instance_count`, capped by what one storage binding holds of the 80-byte
ray objects beside the instances: the renderer asks for a 128 MiB binding, which is 1,677,721 on
either backend here. Raising the binding would resize the geometry arena and virtual geometry's
page pool, which size themselves by it, and change every frame they draw. (*Update 2026-12-08:*
since [ADR 0065](0065-the-geometry-arena-has-one-owner.md)'s "Large arenas" the device does ask for
a larger binding, for the arena alone; this budget still counts 128 MiB.) The instance and object
buffers still start at 64 and double. Past the budget, the instances nearest the camera are kept
(squared distance to each bounds centre, ties to the earlier), in their original order.

### The texture table grows to the device's limit, and a material past it says so
The table starts at 4,096, as before, and doubles as a scene needs it, up to the device's
binding-array limit — on D3D12 an eighth of wgpu's million-descriptor shader-visible heap
(125,000), because a group with a binding array takes its whole length in that heap and the scene's
group is made in each pass that traces, for each frame in flight. It does not start at the limit,
because that group is remade every frame and on D3D12 each slot costs about 80 ns to fill with a
null descriptor. Growing it changes the scene's layout, so the traced reflections' and the probes'
pipelines are rebuilt when it does. A material with any map past the limit loses all of them — a
material half textured is worse than one plainly flat — is traced with its factors, is warned about
once, and is named in the editor's Problems panel.

### Decals and fog volumes are binned by the light grid
Decals sit after the lights in the clustered light buffer (96 bytes each: three rows of the
world-to-local matrix, colour, surface and blend) and fog volumes beside them; the light-cull pass
bins both by bounding sphere, grown by a margin (two pixels, half a froxel for fog, the near plane)
so that nothing is missed at a tile's edge. Each cluster's range is four numbers rather than two,
and the forward shader and the fog froxels walk only their cluster's list, **in the original
order**, so blending is unchanged. That raises decals to **4,096** (64 a cluster) and fog volumes to
**256** (32 a cluster), with the nearest kept past each. An orthographic camera and fog past the
far plane walk every one, as before.

### Reflection probes and photometric profiles are larger arrays
Probes rise to **32** (192 of the 256 cube-array layers every Full device is promised), nearest
kept, each keeping its slot while it stays among them so that walking through a level re-traces
only newcomers. IES profiles rise to **64** layers of their atlas (1 MiB). Both are the arrays they
were, only longer.

## Consequences
- Every scene within the old sizes has the same layouts, table bytes, TLAS sizes, instance order,
  decal and fog blending: the screenshots compared before and after are byte-identical.
- A scene near the D3D12 texture limit would spend some 34 ms of CPU a frame remaking the group.
  Keeping the group between frames would fix it, and wgpu refuses today, because it checks at
  creation that the TLAS the group names has been built.
- Decal images stay at 16 (512 KiB each): raising them needs a texture array that grows. Past
  it a decal paints its base colour, with a warning.
- Profiles are never freed, so the 64 are over a renderer's life, not a level's.
- Every one of these limits, with what happens past it, is a row of the book's generated
  [Limits](../book/src/limits.md) page.

## Alternatives considered
- **Starting the texture table at the device's limit.** Simplest, and on D3D12 17 ms of CPU a
  bind group for a scene with twenty textures.
- **Keeping the first instances past the budget, as before.** Handle order is the order things
  were spawned, which has nothing to do with what a reflection can see.
- **A storage buffer of decals walked whole, raised to a few hundred.** No binding changes, and a
  cost per pixel that grows with every decal in the level rather than the few near it.
