# ADR 0088: Procedural terrain is an authoring step that writes ordinary tiles

- **Status:** Accepted (Phase 51; amended 2026-10-10 when the phase was finished: seamless
  evaluation, global hydrology, the GPU preview, impostors, spline meshes and rivers, the editor
  panels)
- **Date:** 2026-10-09

## Context

Phase 51 asked for generator graphs with erosion and hydrology, a layer stack that can be
changed later, splines, painting by rule, biomes and scattering, heightmap round trips,
impostors, tools, runtime queries and a generated sample, without changing the runtime terrain
format.

The first build evaluated each tile over itself plus a fixed 32-sample margin, routed water
over each tile on its own (normalizing each tile's flow by its own maximum), and then stitched
the tiles' shared edges. Rivers and moisture broke at tile edges, the stitch only hid the edge
row, and the test meant to catch seams allowed 600 steps of difference and could not fail.

## Decision

### Generation writes the tiles the runtime already streams

`ackee_terragen` is an authoring crate. Whatever a terrain is made of, it ends as `ACKTTILE`
tiles and a manifest, streamed, collided and drawn as before. The manifest gains two optional
fields — `stack` (the layers) and `biomes` (the names of the biome map's indices) — and a
terrain without them is unchanged.

### No seams: exact margins, and hydrology over the whole terrain

Every node gives the same value at a sample however the terrain is cut up:

- **Point nodes** (noise, shapes, arithmetic, one-sample selectors) depend only on where the
  sample is.
- **Neighbourhood nodes** depend only on the field within their *reach*: a blur's radius, one
  sample for slope and curvature, a warp's push (clamped to `strength` of the width), two
  samples an iteration for thermal erosion, three for hydraulic erosion (outflow reads the
  neighbours, water reads their outflow, sediment what their water carried), and
  `rounds × (2 × lifetime + 5)` for droplets. Erosion is Jacobi: every cell of an iteration is
  computed from the last iteration's buffers by gathering from its neighbours, never by
  scattering into them, so cells can run in any order and in parallel and give the same bits.
  Droplets start at samples chosen by a hash of the sample's place in the whole terrain, run
  over the ground as their round began, and add what they carve in the order of their starting
  samples; a drop's position is kept as a whole sample and a small offset, so it rounds the
  same way in any region.
- `Graph::needs` works out, from the outputs back, the margin each node must be evaluated with
  for the region's samples to be exact; the margin stops at the terrain's edge, where the whole
  terrain stops too.
- **Hydrology is global.** `FlowAccumulation` and `RiverCarve` read water routed over the whole
  terrain before anything is cut into tiles: the field they read is evaluated over the whole
  terrain, its pits filled by priority flood (each filled sample the smallest float above the
  one it was reached from), and its rain passed down the D8 drainage highest sample first. The
  log scale is the whole terrain's, so a threshold means the same everywhere.

A terrain of up to 2049² samples (8 × 8 tiles) is evaluated whole, which is fastest; a larger
one a region at a time with those margins, and its water routed over every second (fourth,
eighth) sample so the flow grid stays within 2049 a side. Both give the same bits on terrains
both can take, which is what the seam test checks: every field of every tile evaluated alone
equals the same tile cut from the whole terrain. Nothing is stitched any more.

The stack is evaluated the same way: a tile with the one-sample margin its rules need to read a
slope, generators through the prepared graph, splines and water by where a sample is, and paint
from the delta of the tile that owns the sample (on a shared edge, the −X or −Z one). Rules read
flow from a generator's `flow` output below them, never from water routed over one tile.

### Deterministic across platforms

Generation uses `libm` for every transcendental function (`ackee_terragen::math`), so a graph
gives the same bits on Windows, Linux and macOS. Parallel work is per tile, per run of cells or
per scatter cell and collected in order; sums are made in a fixed order. A test pins the hash of
a generated terrain, so a platform whose floats differ fails it, and runs the same generation in
processes with one worker and with four. This is what lets a sample commit its graph and the
tiles' hashes instead of the tiles: the cook and a loose player build them and refuse a
mismatch, saying to run `ackee terrain build`.

### The stack is a value; painted deltas are files named by their content

A paint layer lists `(tile, hash)` pairs naming `<name>_layers/<hash>.delta` files. A stroke
writes a new file and changes the list, so the stack value alone says what the terrain is, and
undo is putting the old value back (`Edit::TerrainStack`, beside the tiles' patches). Old delta
files are left behind; the cook does not pack them.

**Strokes replay exactly.** Where a stroke changed a height, the selected layer takes the value
that, blended over the layers below it at its opacity, quantizes to the stroke's height (solved
for each blend and walked a float at a time where rounding leaves it a step off); where it
changed the paint, the layer takes every splat layer's share in order, the first over everything
below, so the paint gives the stroke's bytes whatever is under it; weights quantize by rounding.
The editor then makes the tiles round the stroke the stack's own evaluation, which they already
are unless a layer above the selected one changes the same ground (or a `Max` layer is asked to
lower it), so what the editor shows is always what a rebuild gives.

**Partial rebuilds.** The editor keeps each stacked terrain's `StackContext` (its files and its
graphs with their water routed) between edits. `StackContext::changed_tiles` diffs the old stack
against the new one (layers added, removed, moved or changed, and for a paint layer only the
tiles whose deltas changed), `StackContext::refresh` reads the files again and reports the
tiles a changed spline's moved control points reach, and the union grows by a ring of tiles
where rules or a scatter read the ground beside a sample. Generators, rules and scatters reach
everything.

### Scattering is per cell, layers pruned in order

Each cell is scattered from a seed made of its coordinates; points stay half a radius inside the
cell, so neighbouring cells never crowd each other and editing one area never moves anything in
another. A layer's points come from its sampler: over the surface, along a spline (each piece of
the curve between two control points on its own, so moving a point moves only what stands
along the pieces it shapes) or in a box. Runtime layers are pruned against stored layers but
never the reverse, so tiles can be written without making the runtime layers at all. Placed
objects are kept clear of through the scatter file's own `obstacles` list (which the editor,
MCP and CLI fill from a scene's colliders, at their own size as physics takes them, a long box
such as a wall as a row of circles along it), never through the scene directly, so the cook builds
the same trees the editor did.

### The GPU path is a preview, held to the CPU

The CPU evaluation is the reference for tiles, hashes and the cook. `ackee_terragen::gpu`
evaluates graphs on the tools' GPU device for the editor's live preview: the noise is the CPU's
hash and gradient noise operation for operation, erosion is the CPU's Jacobi steps a dispatch
each with every buffer kept on the GPU, and hydrology reads the water the prepared graph
routed. Droplets, stamps, long curves and biome tables stay on the CPU. It is held to the CPU
within 1/256 of a normalized height at every sample (Phase 34's rule); the measured worst on
the test graph is 2.7e-3.

### Impostors are baked by rendering, at load

Phase 51g's octahedral impostors are baked by the renderer (`Renderer::bake_impostor`) when a
foliage layer that asks for one loads, from its last level of detail, and drawn as one quad an
instance on both tiers, cross-faded with the meshes by complementary ordered dithers. They are
not baked at cook time: the cook has no renderer, the bake is a few milliseconds of GPU work, and
it is a pure function of the mesh, its material and the settings, so every run on a machine
draws the same atlas (the parity runs compare C++ and Rust on one machine). The baking and the
drawing take any meshes and any instances, for Phase 67's crowds.

**Amended (2026-10-10): any model, the scatter's props, and shadows.** An `impostor` section on
an entity (`ImpostorDesc`: distance, fade, frames, resolution, hemisphere, shadows) bakes an
impostor of what the entity draws -- its mesh and further primitives with their materials, or
its last level of detail -- once the model has arrived, and gives it a `MeshImpostor`. Entities
drawing the same meshes and materials with the same settings share one bake
(`ImpostorLibrary`, released with the last of them), and the renderer draws every entity of one
impostor in one instanced draw. A prefab can carry the section, so the scatter's props, which
are prefab instances, take it from their prefab; a prop layer's own `impostor` is written onto
each prop it places, over the prefab's. Past the fade the model's mesh is not drawn by the camera
and the impostor casts its shadow into the sun's cascades: each billboard turned to the light,
showing the views nearest the light's direction, cut out at half coverage and written at the
baked depth. Where the frame builds the ray scene, the voxel clipmap or the probes, the far
model's mesh is kept for them (and so casts the sun's shadow itself, and the impostor does not),
the same way a model behind a closed room's walls is kept: those passes want the real surface,
and a billboard in the acceleration structure or the clipmap would be a flat card seen from the
side. Foliage keeps its meshes' shadows out to the cull distance, as before.

### Spline meshes are models the engine builds

A spline with a `mesh` lays a crowned carriageway with sinking shoulders swept along its curve,
or bends a model along it (its −Z along the curve, repeated to fill it). A scene draws it by
naming the spline file as its mesh (`mesh: Gltf("road.spline.ron")`); the engine builds the
model when the scene loads, cooked or loose, so a road is never a stale offline ribbon.

## Not built in this phase

- Rendering runtime scatter layers: the game can ask where they grow (`terrain_scatter_near`),
  but the renderer does not yet draw them as it draws grass.
- Prop placement by the cook: props come out of a scatter as a list (CLI `--props`, MCP
  `place_props`), placed in the scene by the editor.
- Impostor shadows for foliage: trees beyond the impostor distance cast shadows with their last
  mesh level, out to the cull distance, as before (models' impostors cast their own). Impostors
  are not in the ray scene or the voxel clipmap; a far model's mesh is, where those are built.
- A generator graph editor in the gameplay graph canvas (ADR 0027): that canvas is built on the
  gameplay graph registry, so the generator has a compact canvas and settings panel of its own
  in the terrain panel.
