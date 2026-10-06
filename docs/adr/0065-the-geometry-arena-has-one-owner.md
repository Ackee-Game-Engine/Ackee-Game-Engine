# ADR 0065: The geometry arena has one owner

- **Status:** Accepted
- **Date:** 2026-09-29

## Context
Phase 23 splits `Renderer` into an assets half that stays in the world and a frame half that goes
to a render thread (see the roadmap, *Phase 23*, and its 2026-09-23 re-audit). The re-audit found
one piece of state it could not place on either side: the geometry arena ([ADR 0033](0033-ray-scene.md),
`crates/ackee_render/src/geometry.rs`), the storage buffers every static mesh is copied into so
that a ray, a meshlet cull and the skinning pass can find its triangles by number.

Both halves allocated from it. An upload (`upload_mesh`, and `replace_mesh`, which frees the old
ranges) inserted the mesh's vertices, indices and meshlets and stored the ranges in the
`GpuMesh`. The draw reserved from the same free lists — a skinned character's posed copy
(`SkinningPass::reserve`) and a terrain tile's grid for the ray scene — and gave those back when
they went out of use. Whichever side allocated past the end grew the buffer, which copies it into
a bigger one and bumps the arena's generation, the number every BLAS and bind group built over the
old buffer is keyed on. With the two halves on two threads, an upload for frame N + 1 would grow or
write the buffer frame N is drawing from, and a `queue.write_buffer` lands at the next submit on
the queue, whichever thread makes it.

The roadmap offered two ways out:

1. **Two regions**: a static region the assets half owns (meshes) and a per-frame one the frame
   half owns (posed copies, cloth copies, terrain grids).
2. **One arena the frame half owns**, with uploads queued to it and ranges handed back by message.

## Decision
**The arena belongs to the frame.** An upload no longer touches it: `upload_mesh` queues the
mesh's copy — its vertices in the arena's layout, its indices and, where the GPU-driven path draws
it, its meshlets — as an `ArenaCommand::Place`, and `replace_mesh` queues an
`ArenaCommand::Replace { from, to }` after the new mesh's `Place`. The draw applies the queue
first thing, in the order it was queued (`GeometryArena::apply`), before anything reads a range.
Growth, the generation and every free list stay inside the arena, on the frame's side.

**Ranges are the arena's to know, not the mesh's.** `GpuMesh` lost its `arena` and `meshlets`
fields; the arena keeps a `MeshPlacement` (vertex range and meshlet range) per mesh handle, and
the passes that read ranges — the ray scene's BLAS builds, the skinning pass, the meshlet draws
and the choice of the GPU-driven path — ask it (`GeometryArena::placement`). Nothing on the
assets side ever needed a range, so nothing is handed back: the "by message" half of option 2
turns out to be unnecessary, and the upload returns its handle at once as before.

Option 1 was not taken because the arena's vertex region is bound whole, as one buffer, by the
skinning pass (which reads a source mesh and writes its posed copy in the same binding), by every
ray-tracing shader (a hit finds its vertices by offset) and by the meshlet cull. Two regions would
mean two bindings and a region index in every one of those shaders, and a posed copy's BLAS built
from one buffer with indices in the other.

## Consequences
- **Byte-identical on one thread.** The draw places the queue in the order the uploads were
  made, before the posed copies and terrain grids it reserves, which is exactly the order in which
  the free lists used to be asked: the same offsets, the same growth, the same buffer contents.
  The growth copy and the writes happen at the start of the draw rather than inside the
  schedule, still before the frame's first submit. Every parity sample is byte-identical at one
  thread and at many.
- **The rule the render thread needs holds by construction**: no asset-half GPU write reaches
  the arena at all, so none can land between frame N's first command and its last submit. A
  replaced mesh's old ranges are freed by the frame, after the frame that last drew them.
- **A mesh's second copy exists from the next draw, not from the upload.** Nothing reads it
  between the two today; code that does in future asks the arena and gets an empty
  `MeshPlacement` until then.
- **The upload keeps its CPU copy until the next draw**: the vertices in the arena's layout (the
  mesh's own buffer is made from the same bytes), the indices, and the meshlets, which are now
  cloned from the mesh data where the old path borrowed them. That is one frame's worth of the
  meshes loaded in that frame.
- **The draw's other writes into asset state are not moved by this record**, and are the rest of
  the roadmap's step 2: garments' cloth copies inserted into the mesh pool
  (`prepare_supplied_cloth`), character materials' wrinkle and pupil uniforms
  (`update_character_materials`), and the foliage sets' per-frame layer buffers. Until they move,
  the packet cannot carry snapshots of the pools in place of the pools, because the draw reads
  back what it inserted.
- **Found while reading the arena**: the ray scene gives a terrain tile's grid back with
  `GeometryArena::remove` rather than `remove_reserved`, and a grid's range carries the index run
  every tile shares, so a tile streaming out frees that run (twice, for two tiles) while the other
  tiles still build from it. It is left as it was here, since fixing it can change a picture and
  this record's change must not; it wants its own commit and test. *Fixed in `2d4021e`*, with a
  test that streams tiles out, places a mesh and reads the shared run back; no parity sample
  had hit it.

## Large arenas (2026-10-01)
Fogbound's painted Veilwood is about 6.8 million vertices with every level of detail, which is
380 MB of arena vertices at 56 bytes each. The device had been created with the WebGPU-class
limits, a 256 MiB buffer and a 128 MiB storage binding, so the vertex region's growth to 512 MiB
panicked the player ("Buffer size 536870912 is greater than the maximum buffer size"), at every
`mesh_quality`.

- **The device asks for the adapter's own** `max_buffer_size` and
  `max_storage_buffer_binding_size`, up to 2 GiB (`LARGE_BUFFER` in `renderer.rs`): the RTX 4070
  reports far more on Vulkan, and D3D12 2 GiB less a byte. The Downlevel tier's adapters report
  the WebGPU-class figures and keep them.
- **Only the arena sizes itself from them.** The fog shafts' tile lists (`fog.rs`), the ray
  scene's instance budget (`ray_instance_limit`) and virtual geometry's page pool read the
  binding limit too, and each keeps the WebGPU-class 128 MiB (`CLASSIC_STORAGE_BINDING`), so
  what they draw and stream is what it was: a raised limit changes no frame that did not need it.
- **A ceiling, not a panic.** A region is one buffer bound whole, so it grows (doubling) only as
  far as the smaller of the two limits. A mesh whose copy would take any region past it is not
  placed: it keeps drawing from its own vertex and index buffers on the vertex path, as every mesh
  did before the arena, and is left out of the ray scene and the GPU-driven cull. The arena warns
  once, with what it holds and its limit. A posed character past it is skinned in the vertex
  shader (as before), and a traced terrain tile past it is left out of the ray scene. So a device
  at the WebGPU floor loads a large level too, drawing what does not fit the classic way; a game's
  `mesh_quality` (ADR 0071) is how it brings the level under the ceiling.
- Chunking the arena into several buffers was weighed and not done: every pass that reads it
  (skinning, the meshlet cull and draw, the ray scene's hit shading, the terrain grids) binds one
  vertex and one index buffer and indexes them with one offset, and splitting that touches every
  one of them for devices that, under the Full tier's own floor, already have the vertex path.
- Tests: `tests/large_arena.rs` (294 MiB of geometry placed and drawn; an arena capped at 16 MiB
  leaves the rest on their own buffers and draws every mesh). The whole Veilwood loads headless at
  `mesh_quality` 0 on the RTX 4070 on Vulkan and D3D12, where the player before this panicked.
  Every parity sample is byte-identical.

## One copy (Phase 33a, 2026-10-03)
Until Phase 33 the arena was a second copy: `upload_mesh` still made each mesh a vertex and an
index buffer of its own, and the vertex path drew from those, so every static mesh was resident
twice wherever the device had an arena. Now the arena is the only copy.

- **No buffers of a mesh's own where there is an arena.** The upload queues its bytes as before
  and makes nothing else; `GpuMesh` keeps its own buffers only on a device without an arena
  (every Downlevel-only one), for a Downlevel skin section (a split, whose vertices are copies of
  their own) and for a garment's per-frame copy (its own vertices over its source's indices).
- **The vertex path draws the arena's slices.** A draw binds the vertex region from the mesh's
  first vertex and the index region (which gains `INDEX` usage) from its first index to its last.
  The indices are mesh-local, so the slice is all a draw needs: the draw is issued from index 0
  with no base vertex, the indirect arguments are untouched and `vertex_index` in every shader is
  what it was, which is why every frame is byte-identical. The foliage draws the same way; the
  voxelizer, which binds whole buffers as storage, is told the mesh's first index and vertex.
- **Past the ceiling, the overflow.** A mesh the arena cannot place is given a vertex and an index
  buffer of its own by the frame, from the bytes the upload queued (`GeometryArena::apply`), and
  drawn from those; a replaced or removed mesh takes its overflow buffers with it.
- **The Downlevel tier.** The arena follows the adapter, not the tier, so a renderer switched to
  Downlevel draws from it as well; nothing is rebuilt. A folded Downlevel section (the whole mesh
  at eight influences) names the mesh whose place it shares (`GpuMesh::geometry_source`).
- `Renderer::geometry_memory_report` gives the arena's bytes, the overflow and what meshes still
  hold of their own; a measured player run prints it. Tests: `tests/large_arena.rs` (no mesh holds
  buffers of its own; the overflow at the 16 MiB cap; a Downlevel switch and a hot reload drawing
  from the arena and the overflow) and every parity sample byte-identical. The saving is in
  `docs/perf.md`, *One copy of geometry*.
