# GPU-driven rendering

A scene with twenty thousand crates in it asks a question the usual frame loop answers badly.
The CPU tests each crate against the camera, finds most of them in front of it, and draws them —
including the ones hidden behind racking, and the back half of every crate that is visible. Then
it does the whole walk again for each shadow cascade.

On a Full-tier GPU, Ackee hands that work to the GPU instead, and makes the unit of the decision
much smaller than a crate. This chapter is about what that changes for you, which is mostly:
nothing you have to do, and a few things worth knowing.

## Meshlets

Every static mesh is split at cook time into **meshlets** — clusters of at most 64 vertices and
124 triangles, each carrying a bounding sphere and a *normal cone*, the cone that contains every
triangle normal in the cluster. Each frame the GPU tests every meshlet of every instance three
ways:

- **Frustum:** is the cluster's sphere inside this view?
- **Cone:** do all of its triangles face away from the viewer?
- **Occlusion:** is it behind something already drawn?

What survives is appended into per-material buckets with indirect draw arguments the GPU writes
itself, and drawn without the CPU learning what was in them.

In the warehouse sample, at 1080p, about **95% of meshlets never reach the rasterizer** — a
little under half of them dropped by the occlusion test alone.

You do not turn any of this on. A static `MeshRenderer` with an opaque or masked material takes
the meshlet path wherever the GPU supports it.

## What stays on the vertex path

- **Skinned meshes.** Their vertices are posed by a joint palette, so a cluster's bounding sphere
  would describe the rest pose and cull the character wherever the animation had put it.
- **Transparent materials**, which must be drawn back to front, in an order the GPU's buckets do
  not preserve.
- **Mirrored instances** (a scale with an odd number of negative axes), and materials that
  [sway](rendering.md#swaying-in-the-wind), are [view models](rendering.md#first-person-view-models),
  cast no shadow or are [graphs](rendering.md#material-graphs).
- **Entities with an [appearance override](appearance.md) or a [highlight](highlights.md)**, while
  they have one.
- **Terrain, foliage, sprites and particles**, which already have culling of their own.

Everything else — the props, the walls, the racking, the crates — is GPU-driven, and a scene mixes
both freely in one frame.

## Mesh shaders

Where the GPU has mesh shaders, each surviving meshlet is drawn by one mesh workgroup that emits
its vertices and triangles directly. Where it doesn't, the same buckets are drawn by an ordinary
indirect draw whose vertex shader fetches through the meshlet's tables. The two paths render the
same image — a test in the engine holds them to it — and the same culling decides what they draw.

Like ray tracing, mesh shaders are a capability *on top of* the Full tier, not a third tier. Today
that means desktop Vulkan and Direct3D 12 — on D3D12 only with DXC, since mesh shaders are Shader
Model 6.5 and the fallback compiler stops at 5.1 (see [Hardware ray tracing](rendering.md#hardware-ray-tracing),
where the same compiler is explained). Metal offers them, but draws wrong frames with them through
wgpu, so on Apple's GPUs the engine takes the indirect draws ([macOS, iPhone and
iPad](macos.md#metal-on-apple-silicon)).

To run a session as though the GPU had neither:

```sh
ACKEE_MESH_SHADERS=off ackee run my_game   # GPU-driven, indirect draws instead of mesh shaders
ACKEE_GPU_DRIVEN=off ackee run my_game     # the CPU-culled vertex path, as before this existed
```

Both render the same scene. They are there for comparing frames and for narrowing down a
rendering bug, and the second is what a Downlevel device does anyway.

## Seeing what it did

Two debug views in the editor's view menu:

- **Meshlets** gives every cluster its own colour, which is the quickest way to see how a mesh
  was split and how much of the screen each cluster is worth.
- **Occlusion culled** draws what the depth pyramid culled and nothing else — the geometry the frame
  decided it could skip.

`Renderer::stats()` reports `meshlets`, `meshlets_culled` and `meshlets_occluded` beside the
existing draw counts, and the Profiler times `meshlet cull`, `deferred meshlet cull` and
`depth pyramid` as ordinary GPU passes.

`ackee cook` reports what it built:

```
cooked 198 files (98 models, 0 textures, 0 sounds; 5684 meshlets, 142k triangles)
```

and the inspector's Mesh section shows the same per mesh, or `none (vertex path)` for a mesh
that has none.

## Getting good clusters

Meshlets are bounded by vertices *and* by triangles, and on most meshes the vertex limit is the
one that binds. A flat-shaded box has four vertices per face and shares none of them between
faces, so 64 vertices is only 32 triangles — a meshlet a quarter full, and four times as many of
them to test and dispatch as the same geometry smooth-shaded would need.

That is worth knowing when you author or generate geometry for a scene like this: **shared
vertices are worth more here than they used to be**. It is not something to contort a model for,
and the warehouse sample is deliberately built the awkward way — but if you are generating
geometry procedurally and have the choice, welding vertices pays twice.

## What it costs

Per-meshlet culling wins where there is something to find and costs where there is not.

In the warehouse the camera's forward pass and depth pre-pass are about **2.7× faster** than the
CPU-culled path: the view is down an aisle, and almost everything in the frustum is behind
something else. The far shadow cascade covers the entire warehouse, so nothing is outside it and
nothing is hidden, and there per-meshlet work is pure overhead — that cascade is slower than an
instanced draw would be.

[`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)
has the measured breakdown on an RTX 4070.

**Video memory.** The meshlet path, the ray scene and the vertex path all read one copy of a
mesh: the *geometry arena*, which holds every mesh's vertices, indices and meshlets in a few
large buffers. A mesh keeps no vertex or index buffer of its own on a GPU that has the arena; a
draw on the vertex path binds the arena from where the mesh starts. A level too big for the arena
on a small GPU still draws -- the meshes past its ceiling are given buffers of their own and take
the vertex path. A measured run of the player (`--frames`, windowed) prints what the geometry
takes -- here a large forest level, every level of detail loaded:

```
mesh geometry: 1432.0 MiB (the arena 1432.0 MiB, 982.4 MiB of it held, 0 meshes past its ceiling in 0.0 MiB, meshes' own buffers 0.0 MiB)
```

Before the arena was the only copy, that level allocated 0.83 GiB more.

## Further reading

- [ADR 0035](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0035-gpu-driven-meshlets.md) — why it is built this way, including the
  things that were tried and measured worse.
- [The samples](samples.md) — `warehouse_rust` and `warehouse_cpp` are the scene all of the above
  was measured on.
