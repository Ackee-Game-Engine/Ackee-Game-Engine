# ADR 0051: Palettes as long as the skeleton, skin sections below Full, and twelve influences

- **Status:** Accepted
- **Date:** 2026-09-24

## Context
Phase 25: the engine's limits become what the device can do rather than what was chosen when
nothing large existed in the repository.

[ADR 0041](0041-character-assets-and-skinning.md) sized characters for Phase 20's test human. The
Full tier's palette was a fixed `array<mat4x4<f32>, 256>`, every character was given a 256-matrix
block at one stride, and an import refused a skeleton above 256 joints. A MetaHuman-class face is
several hundred joints on its own and a film rig is thousands, so the professional assets Phase 24
lets a studio bring in met the refusal first. The Downlevel tier read the first 192 joints of a
deeper rig and collapsed the rest. A vertex took eight influences, where Unreal allows twelve by
default.

Two facts made this cheaper than it looked. The vertex format and the cooked format already carried
joint indices as `u16` (`narrow_joints` writes a byte only when every index fits one), so nothing
on disk had to change to name joint 65,535. And the compute skinning pass (Phase 20) already read
every character's palette out of one runtime-sized array at a per-instance offset; only the vertex
path, the pre-pass and the shadows were fixed at 256.

## Decision

### The palette is a runtime-sized array, packed, and bound through a window
```wgsl
struct Skin { joints: array<mat4x4<f32>> };   // Full
```
`MAX_JOINTS` rises to **65,536**, what a `u16` index addresses. Each character's block is as long
as the longer of its skeleton and the joints its meshes name, rounded up to the offset alignment,
and the blocks are packed one after another (`PaletteLayout` in `renderer.rs`). Draws still bind
their block at a **dynamic offset**, so the bind groups, the pipelines and every pass that already
bound a palette that way keep doing so. The binding's size is a **window** as long as the frame's
longest block — 256 matrices, the old block, until a character needs more, then the next power of
two — and the buffer carries one window of slack after the last block so that its binding fits.

The window runs past a short block into the next character's matrices. No vertex reads them: a
vertex names joints of its own skeleton, and the block is at least as long as the highest joint
its meshes name. Last frame's palettes, which motion vectors read, are laid out identically and
bound at the same offset.

A crowd of small characters costs less than before (a twelve-joint rig is a 768-byte block, not
16 KiB, twice), and a 1,024-joint character costs 64 KiB twice. The import report warns above
`JOINT_BUDGET` (1,024) with the per-frame cost, rather than refusing.

### Below Full, skin sections: a draw per run of triangles whose joints fit
A WebGL2-class device has no storage buffer in the vertex stage and promises a 16 KiB uniform
block, so its palette stays **`MAX_JOINTS_DOWNLEVEL` (192) matrices**. A mesh whose weighted joints
reach past that is split into **skin sections**, as Unreal splits a skinned mesh into chunks:
triangles are taken **in index order, greedily**, and a triangle that would take the running
section past 192 distinct joints starts the next one. Each section keeps a sorted table of the
skeleton joints it names; its vertices name joints by their position in that table.

- The split is computed at import (and at upload for a mesh made any other way) and stored in the
  cooked model. A mesh whose joints fit gets **no sections** and draws exactly as before.
- At upload each section becomes a mesh of its own in the renderer's pool, with its vertices
  (copied where two sections share one), its indices and its influences with local joints. The
  whole mesh keeps its own buffers for the Full tier; the sections exist whatever the tier,
  because the tier can move under a running renderer and the mesh data is not kept.
- On Downlevel the draw list replaces a sectioned mesh by its sections, and each section gets a
  **palette block of its own**, gathered through its table from the character's pose. Nothing
  between the draw list and the pass knows what a section is.

### Twelve influences on Full, folded to eight below it
`JOINTS_2`/`WEIGHTS_2` are read and written by the glTF importer and exporter, and the FBX importer
keeps the twelve strongest where it kept eight. The skin vertex grows a third set at
`@location(10)` and `@location(11)`; the Full tier's `skin_deform` and the compute pass add it
**only where it carries weight**, so an eight-influence vertex is exactly the sum it was. The
Downlevel tier's shaders read two sets: a mesh with a third is drawn there from a copy folded to
each vertex's eight strongest influences (ties in slot order), renormalised, and the split into
sections uses the folded joints.

### Cooked models: version 9 only where it is needed
Mesh flags gain bit 2 (a third influence set follows the second) and bit 3 (skin sections follow
the meshlets). A model that uses neither is still written as **version 8**, byte for byte what
Phase 24 wrote; one that uses either is written as version 9. The reader takes both and refuses the
new flags in a version 8 model, so a reader from before this phase refuses a model it cannot draw
rather than drawing it wrong.

## Consequences
- Every existing cooked model is byte-identical, and every parity sample draws as before: every
  existing character is under 192 joints and eight influences, so none gets sections, a fold or a
  third set, and the window is the old block.
- A large character on Downlevel costs a draw per section (the 1,024-joint test figure's harness
  is five, about one per 192 joints it names), and its vertices at section boundaries are stored
  twice. That is exactly the character that was already expensive, on the tier least able to
  afford it; the import report says how many sections a primitive is drawn in.
- A section keeps the whole mesh's bounds and joint spheres, so it is culled with its character
  rather than on its own.
- Deep hierarchies are walked recursively in places (the glTF importer among them). The limit is
  the joint count, not the depth; a skeleton tens of thousands of joints *deep* is not a rig and is
  not supported.

## Alternatives considered
- **A per-draw palette offset in the object data, with the palette bound whole.** The per-draw
  offset the roadmap describes, carried in the object instead of the binding. It changes every
  skinned shader's addressing and every layout that binds a palette; the dynamic offset already
  *is* a per-draw offset, and a window keeps the rest as it was.
- **Re-ordering triangles so sections are contiguous in the mesh's own index buffer.** Saves the
  copies, but changes the order the Full tier draws in, and with it any pixel two triangles tie
  on. Sections as runs in the existing order, drawn from their own buffers, leave Full alone.
- **Twelve influences on Downlevel.** Twelve skin attributes plus the mesh's own and a morph row is
  within WebGL2's sixteen, but not by much, and it would change the Downlevel shaders every
  existing character draws through. Folding changes nothing for a mesh with eight.
- **Bumping the cooked version for every model.** Simpler to read, and it would change the bytes of
  every cooked model in every pack for a feature none of them uses.
