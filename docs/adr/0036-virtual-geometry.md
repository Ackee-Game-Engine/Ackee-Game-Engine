# ADR 0036: A cluster DAG, streamed by the page and cut by the GPU

- **Status:** Accepted; amended 2026-10-03 (Phase 28g: mesh shaders for the hardware raster);
  extended 2026-10-27 by [ADR 0122](0122-virtual-geometry-breadth.md) (Phase 86: several and
  cut-out materials, wind, canopies, a 64-bit compute rasterizer, displacement)
- **Date:** 2026-09-18

## Context
Phase 18: a scene can hold source meshes of millions of triangles, and a frame draws the part of
each one it can actually see the difference of.

Phase 17 made the *decision* small — a meshlet of a hundred-odd triangles, culled by the GPU —
but it never made the *geometry* small. Every meshlet a mesh has is either drawn whole or not at
all, so a statue of a quarter of a million triangles thirty metres away costs a quarter of a
million triangles, of which the frame can resolve perhaps two thousand. The warehouse hides that
because a crate is forty triangles either way and the interesting question there is whether it is
visible at all. A gallery cannot hide it: nothing is hidden, everything is in frame, and the only
question worth asking is how much of each statue this frame needs.

The usual answer is discrete levels of detail: three or four versions of the mesh, switched by
distance. It has two costs that get worse as the model gets bigger. A switch is a pop, because
the whole model changes at once and the versions do not agree; and a large model is at the wrong
level almost everywhere, because the near end of a statue and its far end are thirty metres
apart and one level has to serve both.

So the unit of detail has to be the cluster, not the model — which means every cluster needs a
*coarser* cluster to stand in for it, and those need coarser ones again, all the way up. That is
a directed acyclic graph, and the whole phase is: how to build one that never cracks, how to get
the part of it a frame needs onto the GPU, how to choose that part on the GPU, and how to draw
clusters that are four pixels across without paying fixed-function triangle setup for each of
them.

## Decision

### The DAG is cooked, and it is its own crate (`ackee_geometry`)
Level 0 is Phase 17's meshlets. Each level after it groups four to eight adjacent clusters by
shared edges, simplifies the group to half its triangles with a quadric edge-collapse simplifier,
and re-splits the result into clusters; a cluster's error is `max(children, simplification)`, so
error grows monotonically toward the root and a cut chosen by error is well defined. It stops
when one cluster is left.

`ackee_geometry` has `ackee_core` and `glam` as its only dependencies, forbids `unsafe` and
builds for wasm, because cooking has to run everywhere the editor does. It is deterministic:
`BTreeMap`s keyed on bit patterns, candidates sorted by `(cost, a, b)`, iteration in index order.
The same mesh gives the same DAG on any machine and any thread count, which is what keeps a
content hash a content hash.

**Group boundaries are locked, and the locks are computed fresh at every level.** A collapse
whose two endpoints are both on a group's boundary is rejected, so the boundary survives the
simplification and the group's neighbours still meet it. Inheriting the locks upward instead —
the obvious economy — stalls the DAG at two levels: everything is a boundary by then and nothing
can collapse.

**The error is projected against the group's bounding sphere, not the cluster's.** Every cluster
a group produced must reach the *same* expand-or-draw verdict, or a cut takes one child of a
group and the coarse parent of its sibling and there is a crack between them. So a cluster
carries its group's sphere (`lod_center`, `lod_radius`, built to nest) beside its own, and the
screen error is measured against that. This is the single invariant everything else rests on and
`every_cut_covers_the_surface_once` is the test that says so.

### `*.ackgeo`, and pages are the unit of everything
A cooked DAG is a header (`ACKVGEO` version 1: cluster descriptors, groups, a page table) and
pages of about 128 KiB, each a separate file and a separate pack entry. Pages are how the asset
streams, how it is cached and how the GPU addresses it — a cluster names a page and an offset
into it, and the resident buffer is a page table away from the asset's own numbering.

Models opt in with `MeshDesc::Virtual(path)` or `virtual = true` in a `<model>.model.ron` beside
the file, so a model is virtual wherever it is named rather than wherever it happens to be
spawned. `ackee cook` builds them on the pool, cached by content hash; the cache writes pages
before the header, so a header found in the cache is a complete entry by construction.

### The traversal walks in waves, and claims groups
`ackee_render::virtual_cull` runs an instance cull and then one indirect dispatch per *wave* —
not per level. A wave expands the groups whose error projects above the error setting and whose
children are resident, and writes the next wave's workgroup count with `atomicMax` as it goes.
Roots are wave 0. Levels would mean a dispatch per level of the deepest DAG in the scene whether
or not anything reached that level; waves mean a dispatch per level anything actually descended.

A group is expanded once per view per frame, which is an `atomicExchange` on a claim word tagged
with `frame * MAX_VIEWS + view`. The tag is per *view* and not per frame, and that is not a
detail: with a per-frame tag the camera claims every group first and the shadow cascades find
nothing left to expand, so a statue casts no shadow.

A CPU mirror (`virtual_geometry_cpu.rs`) walks the same DAG by the same rules, and the tests
compare the GPU's list against it cut for cut. A traversal is easy to make fast and wrong — a
group expanded twice is a statue drawn twice over, a group expanded by nobody is a hole — and
neither shows up in a frame counter.

### A visibility buffer, shaded once a pixel
The cut is rasterized into an `Rg32Uint` buffer: `.r` is the cluster and triangle packed, `.g` is
the instance. No texture is sampled and no light is evaluated while drawing; a statue whose front
is covered by a wall costs the depth test and nothing else. A resolve pass then shades each pixel
exactly once, per material, fetching the triangle back out of its page and solving for where
inside it the pixel is.

The barycentrics and the texture gradients are worked out analytically rather than interpolated,
because a resolve pass has nothing to interpolate: every pixel is a fragment of one full-screen
triangle. The gradients are not a nicety — the pixel beside this one may be a different triangle
of a different cluster of a different model, so `dpdx` of anything would be noise.
`material_set_gradients` feeds them to `textureSampleGrad`, and `shade_lit` is then the same
function the forward path calls.

### The small clusters are rasterized in compute
The traversal sorts its cut into two bins by screen size. Large clusters go through the hardware
pipeline. Small ones — most of a cut, a few pixels across — are walked by a compute shader, one
workgroup per cluster, writing pixels directly: past a certain size a triangle costs more to set
up than it covers.

It is **two passes, not one**. The shape everyone reaches for needs a 64-bit atomic — pack the
depth above the id and `atomicMin` the pair — and wgpu 30 exposes none; the emulations with two
32-bit atomics all have the same race, where the thread that wins the depth is not the last to
write the id. So the first pass lowers the depth per pixel and the second walks the same
triangles again and writes an id only where the depth it computes is the one that won, with
`atomicMin` on the id so a tie goes to the lower one. A rule rather than a race, and the same
frame every run.

Depth is interpolated with plain screen-space barycentrics, not perspective-correct ones,
because clip-space Z is affine in screen space and that is exactly what the fixed-function
rasterizer writes. It has to be: the merge pass writes these pixels into the same visibility
buffer and the same depth buffer the hardware bin drew into, and the depth test decides between
them.

Which rasterizer fills the small bin is a **setting**, not a capability. With it off the hardware
pipeline draws both bins, which is what gives the compute path something to be checked against
that is not a screenshot from last week.

### One proxy for everything that cannot walk a DAG
A cut of the DAG at a centimetre of error is welded back into one mesh and cooked beside the
asset as `<model>.proxy`. Physics wants a triangle mesh, the light bake wants one, editor picking
wants one, a BLAS is built from triangles in the geometry arena, and a GPU that cannot drive
itself has no resident page buffer at all. `ackee_engine::game::mesh_source` is the single place
that decides, so every one of them gets the proxy without knowing it exists.

### The pre-pass reads the visibility buffer
Ambient occlusion, the reflections, the depth pyramid and the temporal filter all read a depth
and motion pre-pass, and a virtual model has nothing to draw into one — the cut is chosen and
rasterized already, and drawing it again would be choosing it again. So the pre-pass runs the
resolve a second time per material, writing velocity, depth and the shading normal instead of a
colour. The velocity is the instance's, from its previous model matrix, so a turning statue moves
against a still camera.

## Consequences

**The storage-buffer budget shapes the bind groups, again.** A stage is promised eight storage
buffers; the traversal wants more tables than that, so the candidate waves and the two bins share
one buffer and the counters, requests and claims share another. The raster and the resolve read
the same six tables but in different stages, and one layout visible to both is over the limit
even though no single shader is — the limit counts the *layout*. So there are two layouts over
the same bindings, differing only in visibility, and the motion pass is a third that binds no
frame uniform at all and carries its matrices in its own uniform instead.

**The object matrices live in the virtual group.** The resolve needs a model matrix in the
fragment stage and the group the vertex path binds them in is visible to the vertex stage alone.

**The frame's clears moved rather than its depth tests.** The raster clears the depth buffer and
writes ids, the resolve clears the colour target and shades, and the forward pass then loads
both. Everything on the vertex path draws over the top with its ordinary depth test — no
comparison between the two paths, one depth buffer they share.

**The render graph culls a pass whose results nothing reads**, and the traversal's results are
read back rather than drawn with, so it is recorded into the frame encoder before the graph runs
rather than as a pass in it. The compute rasterizer is a pass in the graph and stays because the
merge declares that it reads what it wrote.

**Measured, so the sample could be sized honestly.** The builder is linear in triangles: 200k
triangles is 6,330 clusters over 11 levels in 1.6 s, and 2 M is 62,676 clusters over 14 levels in
16.0 s (`cargo run -p ackee_geometry --example time_build`). The gallery in the repository is
sized for a repository rather than at the roadmap's 2–5 M triangles a statue; the numbers that
figure implies are in `docs/perf.md` for what they are.

**Three deviations from the plan, all deliberate.** The Downlevel tier draws one proxy rather
than choosing a coarse cut per instance by distance — choosing a cut on the CPU is work the tier
that cannot drive itself has least to spare, and the tier is a fallback rather than a target. The
resolve's material list is built on the CPU and drawn as one pass per material rather than built
on the GPU and drawn indirectly, because a virtual model names one material and the CPU
therefore already knows the list. And the settings live in the scene's `environment` beside every
other scene-wide rendering setting rather than in an `[rendering]` section of `ackee.toml`, which
describes the project and the window.

## Alternatives considered

- **Discrete levels of detail.** See the context: they pop, and a large model is at the wrong
  level almost everywhere. They remain the right answer for small props, and Phase 19 adds them
  for exactly that.
- **Simplifying without locking group boundaries**, and stitching afterwards. The stitch is the
  hard part and it has to be exact at every level; locking makes the boundary a fact rather than
  a repair.
- **Inheriting the boundary locks up the DAG.** Tried, and it stalls at two levels. Recomputing
  them per group is cheap and is what makes the DAG deep.
- **Per-cluster LOD spheres.** The obvious reading of "project the error", and it cracks: two
  clusters of one group disagree about whether to expand. Group spheres cost one more field per
  cluster and are the invariant.
- **One dispatch per DAG level**, as the roadmap has it. Waves are the same thing when every
  level is reached and cheaper when they are not, and the count comes from the GPU either way.
- **A 64-bit atomic for the compute rasterizer**, as the roadmap has it. wgpu 30 exposes none;
  the two-pass form is the fallback the roadmap also names, and it is deterministic, which the
  atomic form is not obliged to be.
- **Letting the hardware pipeline keep both bins.** It works, it is what runs with the setting
  off, and the compute rasterizer was expected to beat it. It did not: measured on the gallery the
  compute rasterizer cost four times as much, so `software_raster` ships **off** and the hardware
  draws both bins by default (`docs/perf.md`, [ADR 0122](0122-virtual-geometry-breadth.md)).
- **Drawing the clusters a second time for the pre-pass.** It would mean selecting a cut for a
  view whose only purpose is to describe the view already drawn, and the two could disagree.
  Reading the visibility buffer cannot.
- **Skinned virtual models.** A cluster's bounds describe the rest pose, and the DAG is built
  from static positions; `ackee_asset::virtual_geometry` refuses a skinned primitive rather than
  producing something that culls the character wherever the animation put it.

## Amendment: mesh shaders for the hardware raster (Phase 28g, 2026-10-03)

**The hardware raster draws its bins with mesh shaders wherever the GPU has them, and as before
everywhere else.** `VirtualSettings::raster` (`VirtualRasterPath`, the scene's
`virtual_geometry: (raster: ...)`) is `Auto`, `Vertex`, `Mesh` or `MeshAmplified`; `Auto`
resolves to `Mesh` where `RenderCaps::mesh_shaders` and to `Vertex` everywhere else, and so does
any request on a device without them. `RenderStats::vg_raster_mesh` and `vg_raster_amplified`
say which drew.

- **One mesh workgroup a cluster** (`virtual_mesh.wgsl`, 64 lanes): each of the cluster's
  vertices is fetched by the same `vg_vertex` and placed by the same product of the same
  matrices as the vertex path's (`common/virtual_raster.wgsl` holds what the two share), and
  exactly its triangles are emitted. The vertex path's 372 vertex invocations a cluster — every
  corner of 124 triangles, the missing ones folded to a point — become at most 64. The camera's
  raster, its dithered variant and the cascades' depth-only pipelines (and theirs) all have mesh
  versions; the resolve and the pre-pass read the visibility buffer and do not change.
- **The same bits.** The mesh raster's visibility buffer and frame are byte-identical to the
  vertex raster's on Vulkan and on D3D12 (the RTX 4070), with and without an appearance
  override's dither, and the tests hold them to it rather than to a tolerance. A tie between two
  triangles at exactly one depth could in principle resolve differently, since the order a bin's
  clusters are drawn in is the traversal's arrival order on either path; none of the test scenes
  has one.
- **The ids travel as builtins.** The packed cluster and triangle is the triangle's
  `primitive_index`, which a mesh shader writes and the fragment stage reads back as written; the
  instance and the appearance coverage, being the whole cluster's, are flat vertex outputs. Not
  `@per_primitive` locations: naga 30 writes those into HLSL as `LOCn : primitive`, which DXC
  takes for a second semantic named `primitive` and refuses as soon as there are two. The mesh
  path therefore needs `PRIMITIVE_INDEX`, which `RenderCaps::MESH_SHADER_FEATURES` now includes
  (the geometry-shader feature on Vulkan, always there on D3D12; every GPU with mesh shaders has
  it).
- **The grid is two-dimensional.** A bin can hold more clusters than one dimension of a mesh
  dispatch may count — 65,535 on D3D12, and wgpu's recommended floor, which the device used to be
  created with, is 1,024 in all — so a small compute pass after the traversal
  (`cs_vg_mesh_args`) lays each bin's count out as rows of up to 32,768 workgroups, clamped to the
  device's per-dimension limit and its total; a workgroup in the last row's tail emits nothing.
  The renderer now asks the adapter for its real mesh and task workgroup limits rather than the
  floor. The meshlet path had the same 1-D count, unprotected; its buckets are laid out the same
  way, the grid written into the per-draw uniform the mesh shaders already bind, so their storage
  bindings stay within the eight the Full tier promises. A test-only knob
  (`Renderer::set_mesh_row_width`) narrows the rows so both are tested on many rows.
- **Workgroup memory is not zeroed for mesh stages** (`shader::mesh_stage_options`, the meshlet
  path's too). naga's HLSL zeroes it with the first lane alone, and a mesh shader's outputs live
  there until the end: on D3D12 that serial store made the mesh raster slower than the vertex path
  it replaces (1.117 against 0.811 ms; 0.444 ms without it). Every engine mesh shader writes all
  the outputs below the counts it sets, which is all the copy to the real outputs reads. The
  amplified pipelines keep the zeroing: wgpu 30 compiles a task stage with its mesh stage's
  setting, and naga 30's HLSL for an unzeroed task stage passes its inner function a
  `local_invocation_index` the wrapper never declared.

**Amplification was measured and does not pay.** The task variant never decides visibility —
the traversal has, for every view, and a task shader that culled on its own would starve the
depth pyramid as Phase 17's did — so all it can do is expand: a task workgroup launches the mesh
workgroups of 64 of the bin's clusters. On the stress scene (`examples/virtual_raster_bench.rs`:
52,111 clusters in the camera's cut and 24,726 in four cascades, 1920×1080) the camera's raster
and the cascades together took 0.564 ms (1,773 fps) on Vulkan with the mesh path, 0.651 ms
(1,535 fps) with the task stage and 1.304 ms (767 fps) with the vertex path; on D3D12 0.613,
1.349 and 1.205 ms (1,632, 741 and 830 fps) — the task stage slower than no mesh shaders at all
there, since it keeps the zeroing. On the gallery the task stage was 2% slower than none on
Vulkan and 21% on D3D12. The bar for `Auto` to take it was 10% and 0.05 ms *faster*; so `Auto`
never does, and `MeshAmplified` remains a setting for measuring. A richer payload — each
cluster's view-model matrix, multiplied once in the task stage so the mesh lanes need not — was
49% slower than the plain mesh path on Vulkan and does not build on D3D12 at all: naga 30's HLSL
copies the payload into the mesh entry point's inner function by value, and DXC cannot lower the
copy of an array. The payload is the batch's first slot, a scalar. A second task variant that
expanded whole instances into their runs of clusters (the traversal writing one entry an
instance run) was not built: it needed the first to show something to build on, and it did not.
Numbers: [`docs/perf.md`](../perf.md), *Virtual geometry through mesh shaders*.
