# ADR 0029: The voxel clipmap

- **Status:** Accepted
- **Date:** 2026-09-16

## Context
Phase 13 lights scenes as they change: a door opens, the sun moves, a lamp turns on, and the
indirect light follows within a few frames. The probe volumes Phase 7 bakes cannot, and the
path tracer that fills them takes seconds per volume on the CPU.

Dynamic diffuse global illumination traces rays from probes every frame, so the rays need a
scene they can hit in a few microseconds each. Hardware ray tracing gives one, but it is Phase
16's: it needs acceleration structures, an extension not every Full-tier GPU has, and a
fallback for the ones that don't. The fallback has to exist either way, so this phase builds
it first.

The options for that fallback were:
1. **Signed distance fields per mesh**, sphere-traced. They are accurate and cheap to trace,
   but every mesh needs a baked field, skinned and edited meshes need rebuilding, and a scene
   needs its own structure over the fields.
2. **One voxel grid over the level.** Simple to trace, but a 2 km island at any useful
   resolution does not fit in memory, and most of it is empty.
3. **A voxel clipmap:** a few nested grids around the camera, each coarser and wider than the
   last. Fixed memory, detail where the camera is, and the same trace everywhere.

The options for filling it were hardware rasterization into a storage texture (the classic
"voxelize with a geometry shader" path, which WebGPU has no geometry shaders for, and whose
fragment-stage storage writes the Downlevel tier cannot do at all) and compute.

## Decision
The scene is voxelized into a clipmap of three cascades, in compute, every frame that asks
for it (`crates/ackee_render/src/voxel.rs`, `shaders/voxel_*.wgsl`).

### Shape
- Three cascades of 64³ voxels. Each cascade's voxels are four times the size of the previous
  one's, so it reaches four times further: at the default 0.25 m, 16 m, 64 m and 256 m across.
- Every cascade is centered on the camera and its corner snapped to its own voxel size, so a
  voxel keeps covering the same piece of the world while the camera moves and what it holds
  does not shimmer from frame to frame.
- A voxel holds albedo with an opacity, a normal, and the light the surface emits.
  `VoxelSettings::enabled` is off by default, so a game that traces nothing pays nothing.

### Filling it
- **Clear, voxelize, resolve**, three compute passes. The voxelize pass runs once per object
  and cascade the object's bounds reach, a thread per triangle, reading the mesh's vertex and
  index buffers as storage buffers (they gain `STORAGE` usage where the adapter supports it).
- A triangle rasterizes along the axis it faces most. Its footprint on the other two is walked
  column by column, with the edge tests dilated by half a voxel so that it covers every column
  it touches at all, and it fills the voxels its plane passes through over each column — at
  most two, because the dominant axis holds the largest part of the normal. A surface exactly
  on a voxel boundary goes in the voxel above it.
- Writes are `atomicMax` on a packed value. Two surfaces in one voxel therefore leave the same
  one behind whatever order the threads run in, and rendering a frame twice on one GPU
  voxelizes it identically — which the C++ and Rust sides of a sample have to, since parity
  compares their screenshots byte for byte.
- Albedo and normals pack into a `u32` with an all-ones fourth channel (so an occupied voxel
  is never 0); emissive light packs as RGBE, whose shared exponent sits in the top byte, so
  the maximum keeps the brightest surface. The three channels share one storage buffer, one
  after the other: a compute stage may bind only four storage buffers, and the voxelize pass
  already needs the vertices and the indices.
- The resolve pass unpacks the buffer into three 3D textures the tracing passes sample:
  `Rgba8Unorm` albedo and opacity, `Rgba8Snorm` normals, `Rgba16Float` emissive light. The
  cascades stack along Z in each, so one texture serves all of them; a trace clamps its Z
  within the cascade it is in, and hardware filtering never crosses the seam between two.

### What it costs and what it leaves out
- 9.4 MB of packed buffers and 12.6 MB of textures per renderer, and nothing when the
  clipmap is off (the buffers are still allocated; the passes don't run). A second renderer on
  the same device (the editor's client viewports) has its own.
- **Skinned meshes are not voxelized.** The voxelizer reads a mesh's vertices as they were
  uploaded, without its joint palette, so a character would stand in its bind pose. Leaving it
  out is the lesser error.
- **Albedo is a material's base color factor, not its texture.** Sampling the texture would
  need the material bind group in a compute stage, which its layout doesn't allow today.
- The Downlevel tier has no clipmap: it has neither compute shaders nor storage buffers, and
  stays on baked probe volumes, as the phase's plan says.

## Consequences
- Phase 13's ray marching, light injection and DDGI probes have a scene representation that
  costs a fixed amount of memory and needs no preprocessing, so a level that is edited or
  streamed needs no bake for its dynamic light.
- The `Voxels` debug view marches the clipmap a ray per pixel and tints each hit by the
  cascade it came from, which is how the cascades, the snapping and the packing are checked by
  eye; `Renderer::read_voxels` reads a cascade back for tests.
- The parity rules hold: voxelization is order-independent, so the C++ and Rust builds of a
  sample still produce the same image.
- Phase 16 replaces the trace, not the clipmap: hardware ray tracing becomes the fast path for
  DDGI rays, and the clipmap stays as the fallback for GPUs without it.
