# Virtual geometry

A statue of a quarter of a million triangles, thirty metres away, covers about two thousand
pixels. Drawing all quarter of a million of them is not a rounding error — it is the whole cost,
and it is paid again for every statue in the hall and again for every shadow cascade.

[GPU-driven rendering](gpu-driven.md) made the *decision* small: a meshlet of a hundred-odd
triangles, kept or dropped by the GPU. It never made the *geometry* small. Virtual geometry does:
at cook time a mesh becomes a graph of clusters at every level of detail, and each frame the GPU
picks the cut of that graph whose error on the screen is under a pixel, streams the pages it
needs, and shades each pixel exactly once.

This chapter is about what that changes for you, which is mostly: one line in a settings file,
and a few things worth knowing.

## Turning it on

A model becomes virtual geometry in one of two ways.

A settings file beside it, which applies wherever the model is named:

```ron
// assets/models/statue.gltf.model.ron
(
    virtual: true,
)
```

Or a scene or prefab naming it directly:

```ron
(
    name: Some("Statue"),
    mesh: Some(Virtual("models/statue.gltf")),
    material: Some((roughness: 0.55, metallic: 0.0)),
)
```

The settings file is usually what you want: a model is either worth streaming or it is not, and
that is a property of the model rather than of each place it is spawned.

`ackee cook` then builds the graph and reports it:

```
cooked 259 files (8 models, 0 textures, 0 sounds; 4959 meshlets, 305k triangles;
                  10k clusters 11 deep in 225 pages)
```

A loose run and the editor have no pack to read that from, so they **build the graph at load**
instead — the same code, the same bytes, and about a second for a couple of hundred thousand
triangles, every time the model is first spawned. That is what cooking is for, and it is the
reason the editor and a packaged game show you the same scene rather than one with clusters and
one without.

## What the cook builds

Level 0 of the graph is the meshlets the model already had. Each level after it takes four to
eight neighbouring clusters, simplifies the group to half its triangles, and splits the result
back into clusters. A cluster's error is the worse of its own simplification and its children's,
so error only grows toward the root, and "every cluster whose error is under a pixel" is a
well-defined thing to ask for.

The clusters are packed into **pages** of about 128 KiB, which is the unit of streaming: a page
arrives or it does not, and a cluster whose page has not arrived is not drawn — its resident
parent is drawn instead, coarser, until the page lands. You never see a hole, only a delay.

Cooking is cached by content hash and runs on the thread pool, so a second cook of an unchanged
model is a file copy. It is also deterministic: the same model gives the same bytes on any
machine and any thread count.

## What a frame does

1. **Instance cull** drops whole models outside the view.
2. **Traversal** walks the graph in compute, one dispatch per wave, expanding a group when its
   error projects above the error setting and its children are resident. The result is a *cut*:
   a set of clusters that covers the surface exactly once.
3. **Raster** draws the cut into a visibility buffer — which cluster, which triangle, which
   instance. Nothing is shaded and no texture is sampled.
4. **Resolve** shades each pixel once, per material, reading the triangle back out of its page.

The same traversal runs for each shadow cascade, at a coarser error: a shadow edge is a few
texels of blur wide and detail finer than that is triangles nothing can see.

Everything that is not virtual geometry is unaffected. The two paths share one depth buffer, so a
wall in front of a statue covers it and one behind it does not, and a scene mixes both freely.

## What it costs, and when it pays

In the gallery sample at 1080p on an RTX 4070, the forward pass and the shadow cascades are each
about **2.6× cheaper** than drawing the same statues whole — 0.16 ms against 0.42 ms — with the
raster and resolve costing 0.28 ms of their own. The saving is mostly not triangles: at these
distances a cut at one pixel of error is not far off the source mesh. It is that a pixel is
shaded once whatever is drawn over it, and a hall of statues at overlapping depths is a lot of
overdraw.

The dial to reach for is **cluster error**, in the scene's environment:

```ron
environment: (
    virtual_geometry: (error: 1.0, page_budget_mib: 512, max_pending_reads: 8),
),
```

One pixel is as fine as the screen can show. Raising it trades detail for triangles, which is
what a scene missing its frame budget should try first; a background model can carry an override
of its own in its `.model.ron`.

## Materials, cut-outs and wind

A virtual model draws each of its clusters with **its own material slot's material**, up to
eight a model: the engine hands a model of several materials over by glTF index, and the
entity's own material stands for the first primitive's, as on the vertex path.

- **Cut-out (masked) materials** — leaves, fences, grilles — are alpha-tested where the
  visibility buffer and the shadow cascades are written, so light comes through a leaf's holes.
  Their clusters, and those of **two-sided** materials, are drawn a material at a time with the
  material bound (through mesh shaders where the GPU has them); a scene's cut-out materials are
  usually few, so keep them so.
- **Material graphs** draw through their graphs, a masked graph's opacity mask included.
- **Swaying materials** (`sway: true`) lean in the wind on clusters exactly as on the vertex
  path, shadows and motion vectors included, and a model the wind leans into the frame is drawn.
- A material with `cast_shadows: false` stays out of the cascades.

`Renderer::stats().vg_clusters_material` counts the cut-out and two-sided clusters.

## Foliage as virtual geometry

A foliage file can ask for its layer to be drawn as virtual geometry:

```ron
(
    version: 1,
    lods: [(mesh: "models/palm.glb", distance: 40.0), /* ... */],
    cull_distance: 450.0,
    virtual_geometry: true,
)
```

Every instance out to the cull distance is then the first level's model as a cluster DAG, its
detail chosen per instance on the GPU, in place of the levels and the impostor. On a wood of
20,000 palms at 1080p that was 13–17% less GPU time than the levels and an impostor on the
RTX 4070, and 1–1.5 ms more CPU time a frame ([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)),
so measure a CPU-bound scene. A virtual layer sways by its material's `sway`, not by the layer's
`wind`, and a GPU without virtual geometry draws the levels as before.

## Displacement

`ackee_asset::virtual_geometry::build_displaced` bakes a height map into a model's triangles
before its DAG is built: subdivided, pushed along the normal, closed across UV seams. On a rock
close-up it draws real relief for what parallax costs; the price is disk (a rock of 1.3 million
triangles is 119 MB of pages) and cook time. The model settings do not offer it yet.

## What stays on the other paths

- **Skinned meshes.** A cluster's bounds describe the rest pose, and the graph is built from
  static positions, so a skinned primitive is refused at cook time rather than culled wherever
  the animation had put it.
- **Physics, picking and the light bake** use a **proxy**: one welded mesh cut from the graph
  at a centimetre of error, cooked beside the model as `<model>.proxy`. You do not reference it;
  anything that loads the model gets it. **Ray tracing** uses it too, except on a GPU with RTX
  Mega Geometry, where rays hit the clusters themselves (below).
- **Downlevel GPUs** draw the proxy too. A scene with virtual models still renders there, at the
  proxy's detail.

## Ray tracing the full detail (RTX Mega Geometry)

Traced reflections, the dynamic probes' rays and the shadow rays at their hits see a virtual model
as its proxy on most GPUs: a centimetre away from what the raster draws, which shows as a
reflection that is smoother than the statue and a probe that misses a crease. On an NVIDIA GPU
whose Vulkan driver has `VK_NV_cluster_acceleration_structure` (driver 572.16 or later), the ray
scene is built from the **clusters themselves** instead:

- Every cluster of a resident page gets a small acceleration structure of its own (a **CLAS**),
  read straight out of the page as it lands, and gives it back when the page is evicted, so what
  rays can hit follows the page budget rather than the size of the source meshes.
- Each virtual model within ray reach gets a **cluster BLAS** over a *ray cut*: a millimetre of
  error per metre from the camera (about a pixel's angle at 1080p), never coarser than the proxy,
  from pages that are resident. Rays look behind the camera and into reflections, which the
  raster's screen-space cut does not, so the ray cut is its own; it is only worked out again when
  the camera has moved a tenth of the way to the model or the model's pages have changed.
- A model whose ray cut would need a page that is not there yet traces its proxy, exactly as
  every other GPU does. The proxy is the floor.

It is **on by default in the windowed player** wherever the driver has it, and off everywhere
else: headless runs, screenshots, `ackee parity` and the editor make the device every machine
makes, so their pictures do not depend on the GPU's vendor. A game can switch it with the graphics
setting `mega_geometry` (0 or 1) and read `mega_geometry_available` and `mega_geometry_active`
back; a run with a frame limit prints what it held at the end. From Rust,
`Renderer::set_mega_geometry`, and `ackee_render::mega_geometry::allow_mega_geometry` (or
`ACKEE_MEGA_GEOMETRY=on`) before a renderer is made to ask for the device extensions in a tool of
your own. `Renderer::stats().mega_geometry` counts the models traced through clusters and through
proxies, the CLAS and cluster BLAS built and held, and the GPU time of their builds.

What it does not do yet: skinned characters still trace a refitted triangle BLAS, the top level is
an ordinary TLAS rebuilt every frame rather than a partitioned one, and Direct3D 12 takes the
proxies. [ADR 0063](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0063-rtx-mega-geometry.md)
has why, and [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)
what it costs.

## Seeing what it did

Three debug views, in the editor's view menu:

- **Clusters** gives every cluster its own colour, so the cut is visible as the patches it is.
  Anything on another path keeps its own colour, which is what tells a virtual model apart from a
  mesh beside it.
- **Cluster level** colours by how far up the graph each cluster came from: green at the source
  triangles, through yellow, to red at the root. A model that is all one colour is a cut that
  never moved.
- **Cluster pages** gives a colour per *resident slot*, so a fly-through shows what is streaming. Patches
  that change colour are pages arriving; patches that keep changing are page thrash, and the page
  budget is too small.

`Renderer::stats()` reports `vg_pages_resident`, `vg_pages_requested`, `vg_instances`,
`vg_clusters` and how the cut split between the two rasterizers, and the Profiler times
`virtual raster`, `virtual resolve` and the compute rasterizer's passes as ordinary GPU passes.

## The compute rasterizer

The traversal sorts its cut into two bins by how large each cluster came out on the screen, and
the small bin can be rasterized in a compute shader instead of drawn — past a certain size a
triangle costs more to set up than it covers.

Where the GPU has 64-bit atomics it rasterizes in **one pass**, writing a pixel's depth and id as
one word; elsewhere in two. Both draw the same picture bit for bit.

It ships **off**: even in one pass it loses to the mesh-shader raster drawing that bin (0.56
against 0.38 ms on a stress scene on the RTX 4070), though it beats the vertex raster by a
third. Turn it on with `virtual_geometry: (software_raster: true)` and measure — both paths draw
the same picture, and a test in the engine holds them to it, so the only thing that changes is
the cost.

## Mesh shaders

On a GPU with mesh shaders — every RTX and every RX 6000 and later, on Vulkan and on Direct3D 12
with DXC — the hardware raster draws its clusters with one mesh workgroup each, which places a
cluster's vertices once and emits exactly its triangles. Without them, and on Metal, it draws each bin as one
indirect draw of a fixed 124 triangles a cluster through a vertex shader, which fetches every
corner of every triangle. The two write the same visibility buffer bit for bit, so the choice is
a cost and never a picture; `virtual_geometry: (raster: Vertex)` forces the vertex path for
measuring, and `MeshAmplified` puts a task stage in front of the mesh one, which measured no faster
than none on every scene it was tried on ([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)).
The frame's statistics say which drew: `vg_raster_mesh` and `vg_raster_amplified`.

## Further reading

- [ADR 0036](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0036-virtual-geometry.md) — why it is built this way, including
  the things that were tried and did not work.
- [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md) — the measured breakdown, and what
  the gallery does not measure.
- [The samples](samples.md) — `gallery_rust` and `gallery_cpp` are the scene all of the above was
  measured on.
