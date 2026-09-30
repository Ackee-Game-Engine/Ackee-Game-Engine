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
  this record's change must not; it wants its own commit and test. *Fixed in `282c9d7`*, with a
  test that streams tiles out, places a mesh and reads the shared run back; no parity sample
  had hit it.
