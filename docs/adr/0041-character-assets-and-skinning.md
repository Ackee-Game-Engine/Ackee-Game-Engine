# ADR 0041: One skeleton, every primitive, and one skinning pass a frame

- **Status:** Accepted; the 256-joint and eight-influence limits superseded by
  [ADR 0051](0051-runtime-palettes-skin-sections-and-twelve-influences.md) (Phase 25: 65,536 joints,
  twelve influences, skin sections on Downlevel)
- **Date:** 2026-09-19

## Context
Phase 20: the engine imports, cooks, poses and draws a character somebody would ship.

The only character in the repository was an eleven-joint robot, and every part of the path from a
glTF file to a frame was sized for it. The importer took the **first skin** of a file and ignored
the rest, so a body with its own skin, eyes with theirs and a coat with a third arrived as a body.
A `MeshRenderer` held **one mesh and one material**, so a model of six primitives drew one of
them. The joint palette was a shared uniform of **64 matrices** and a deeper skeleton was
**silently truncated**, which shows up as a character whose fingers are welded to the world
origin. **Morph targets were dropped** on import, so there was no way to move a face at all. And
four influences a vertex is the limit a shoulder gives itself away at.

Underneath that is a second problem the robot never had. A vertex shader can deform a skinned
mesh — that is how it has always been done — but it cannot deform it *once*. A character in a
frame with a depth pre-pass, four shadow cascades and two shadowed spot lights is skinned seven
times, and a ray query cannot read the result of any of them. Phase 16 had already worked around
that for ray tracing by posing a traced character into the geometry arena with a compute pass of
its own. A hundred characters made that workaround the main path.

## Decision

### Every skin merges into one skeleton, with alias joints where they disagree
`gltf_import::Rig` walks the whole document and builds one `Skeleton` from every skin. A joint is
identified by its glTF **node**, so two skins naming the same bone share it.

Two skins can disagree about a bone. Clothes modelled around a posed body carry a different
inverse-bind matrix for the same node, and that is not a mistake to normalise away — it is the
offset that puts the coat on the body. So when a second skin's bind for a node differs from the
first's by more than `1e-5`, the importer adds an **alias joint**: a joint named
`"{bone}~skin{N}"`, parented to the real bone, with an identity rest pose and the second bind
matrix. It has no node of its own. It moves exactly as the bone moves, and the coat's vertices
point at it instead.

Three more things come along:

- **Sockets are weightless joints.** A node below a joint that no skin names — the empty a rigger
  put at the muzzle, the bones between bones — becomes a joint with an identity inverse bind and
  no vertex weights. A socket is then a joint index like any other, and nothing downstream has to
  know the difference.
- **A mesh parented to a bone is bound rigidly to it**, with one influence of weight 1. A sword in
  a scabbard does not need a skin.
- **A file with no skins but animated nodes gets a skeleton of its nodes.** A door, a turret or a
  conveyor then imports with its clips instead of without them, and every mesh in it is rigid.

A skeleton over `MAX_JOINTS` is an **error naming the count**, not a truncation: *"the skeleton has
N joints (the limit is 256); remove helper and twist bones the mesh is not weighted to, or split
the character"*.

### `MeshParts` beside the renderer, not a material list inside it
The obvious change is to give `MeshRenderer` a `Vec<(mesh, material)>`. It is also a change to
about ninety places in the engine, the editor and the tests that build a one-primitive
`MeshRenderer` today, each of which would have to be read and rewritten to say the same thing.

So primitive 0 stays where it is and the rest go in a **sibling component**:

```rust
pub struct MeshPart { pub mesh: Handle<GpuMesh>, pub material: Handle<Material> }
pub struct MeshParts { pub parts: Vec<MeshPart> }
```

`MeshRenderer` (or `SkinnedMeshRenderer`) is material slot 0; `parts[0]` is slot 1. They draw at
the same transform and, for a skinned model, from the same palette. `MeshPart` is `Copy` — two
handles — and `MeshParts` is not, because it owns the vector; a spawn clones it.

The cost is that "the primitives of a model" is two places rather than one, and every pass that
walks meshes has to walk both. The benefit is that nothing that worked before this phase was
touched, which is what let the phase land a milestone at a time without a golden image moving.

### 256 joints in a storage palette, 192 in a uniform, one stride
```rust
pub const MAX_JOINTS: usize = 256;
pub const MAX_JOINTS_DOWNLEVEL: usize = 192;
```

The Full tier reads the palette out of a storage buffer and carries all 256. A WebGL2-class
device reads a **uniform block**, and sixteen kilobytes is all such a device is promised: 192
matrices is 12 KiB, which leaves room for the rest of the draw. A character with more joints than
that still draws on Downlevel, posed by the first 192 rather than refused — the import report
warns, and a partly posed character is a better failure than none.

**The stride between two palettes is one number for both tiers**: `MAX_JOINTS * 64` bytes rounded
up to the larger of the device's uniform and storage offset alignments. It has to be. The tier can
move under a running renderer, and an offset computed for a 192-matrix block does not suit a
256-matrix binding; one stride means nothing between the animator and the draw has to know which
block is bound.

### Eight influences, at vertex locations 7 and 8
`JOINTS_1` and `WEIGHTS_1` become `joints1` and `weights1` on the skin vertex, declared at
`@location(7)` and `@location(8)` in `forward.wgsl`, `motion.wgsl` and both entry points of
`shadow.wgsl`, and summed by `skin_deform` alongside the first four. Weights are normalised over
all eight at import; a vertex whose weights sum to zero gets `[1, 0, 0, 0]`, and an unweighted
slot is forced to joint 0 because exporters leave junk there.

The second set is dropped where no vertex of a mesh uses it, which is every mesh written before
this phase and most written after it.

### Morph targets are sparse, and shape names live on the model
A `MorphTarget` stores `indices` (increasing vertex indices) and delta lists parallel to it. Fifty-two
shapes over a face each move a few hundred vertices around the mouth or one eye; dense targets
would be mostly zeros. `normals` and `tangents` are empty where the file has none, and the
shading then keeps the base normal.

The **names live on the model** (`ModelData::morph_names`, the union over its meshes in first-seen
order) and a weight is an index into that list. One weight therefore drives the same shape on the
face, the lashes and the beard — which is what a character *is*, and what a per-mesh list of names
would have made into a bookkeeping problem for gameplay.

The GPU wants the opposite arrangement. A shader has a vertex and wants its deltas; walking every
target's index list to find out whether this vertex is in one of them is the whole table per
vertex. So `upload_morphs` turns the shapes inside out once, at upload: records sorted by
`(vertex, slot)`, with the target carried in the record, and a two-word range per vertex. Fifty-two
shapes come to a few records for most vertices and none at all for the back of the head.

### Cooked model version 7: the encoder is lossless, quantizing is a separate step
Version 7 adds eight influences, vertex colours, morph targets, cubic-spline and morph-weight
keys, material variants, and quantized attributes.

The two halves are deliberately apart. **`quantize_character_meshes` is where precision is given
up**, once and visibly: it snaps normals, tangents and morph deltas onto signed 16-bit fractions
(deltas scaled by each target's largest component) and weights onto unsigned ones, on the meshes
that have morph targets or eight influences — the ones whose size is what quantizing is for.
Positions and texture coordinates are never touched, because collision, parity and tiling all read
them exactly.

**`encode_model` stays lossless.** It writes a mesh's attributes in 16 bits only when every value
*already* sits on the grid — tested by round-tripping each component and comparing bit patterns,
not by an epsilon — so whatever goes in comes out bit for bit, quantized or not. The same rule
applies to animation channels: a channel whose every key is already on its grid is written short.

`compress_animations` is the matching step for clips: fit each linear channel with as few keys as
stay within half a millimetre and a twentieth of a degree, then snap what is left onto the same
grids. Step and cubic-spline channels are left alone — a step channel's keys are all meaningful and
a spline's tangents are its author's intent.

The `[cook]` defaults are `compress_textures = true`, `quantize_meshes = true`,
**`compress_animations = false`**. The odd one out is not timidity. `ackee parity` compares a
packaged run against a loose-file run **byte for byte**, and a clip with fewer keys samples to a
slightly different pose; turning it on for every project would fail that comparison for every
sample that ships. A project that wants the megabytes asks for them and expects parity to
disagree with its loose files afterwards.

### One skinning pass a frame, into the geometry arena
`ackee_render::skinning` poses every skinned draw the frame needs — once — into a copy of its mesh
in the geometry arena, keyed by `(entity, primitive)`. What comes out is an ordinary unskinned
mesh: the forward pass draws it, each cascade draws it again, the pre-pass reads it, and the
acceleration structure over it is **refitted** rather than rebuilt. A posed copy takes the
pipeline, the batching and the bounds of an unskinned mesh, which is why so little else had to
change.

Blendshapes are applied **before** the joints. The other order would pose the neutral face and then
add the open mouth in the neutral head's space.

Linear blend skinning is the default; `SkinningMode::DualQuaternion` blends the screw motion
between joints instead, so a forearm twisted a half turn carries its section round rather than
pinching to a point. It costs more and cannot carry scale, which is why the choice is the
character's and not the engine's.

**Motion vectors come from a side buffer, not a second copy.** The pass also writes the posed
positions on their own into one of two small buffers it alternates between; the one it did not
write this frame holds last frame's pose. Three floats a vertex rather than a second copy of
everything, because that is all the pre-pass asks for and a second arena copy of a crowd is a
hundred megabytes. A copy reserved but not *posed* last frame — a character culled for a frame and
back the next — is marked cold and gets no motion rather than a smear across the screen, and the
same is true for the frame in which the position buffers have to grow.

**A crowd is one dispatch per mesh.** The per-instance numbers — where the copy goes, which palette
poses it, which weights shape it — are a table the invocation reads, indexed by a flat
`(instance, vertex)` id. A hundred characters sharing a mesh are a hundred rows and one
`dispatch_workgroups`; a group past 4096 instances is split so a crowd of any size draws.

**Bounds come from the pose.** A posed character's bounds cannot be its bind-pose box — an arm
raised leaves it — and cannot be recomputed from the posed vertices, which are on the GPU by the
time the CPU wants to cull. So each joint carries, from upload, the sphere of everything it
influences at any weight above zero; each frame the palette moves the spheres and their union is
the box. Joints that influence nothing contribute nothing, which is what stops a hundred helper
bones inflating a face. A copy nobody wants is never reserved, so a culled character costs no
dispatch at all.

**The fallback is the vertex path.** The arena is bounded by the largest storage buffer the device
will bind, not by memory, and going past it is a validation error rather than a slow frame. So the
pass stops handing out copies before it gets there, warns once, and the characters that missed out
are skinned in the vertex shader as they were before there was a pass. The same path runs on
Downlevel, where the palette is a uniform block and there is no compute pass to read it, and
whenever `ACKEE_GPU_SKINNING=off` says so — which is what gives the compute path something to be
checked against that is not a screenshot from last week.

### `*.character.ron` is a list of what a character is made of
A character is not one file. It is a model, the lower levels of detail that share its skeleton, a
ragdoll, an animation graph and a rig, grooms of hair, cloth regions, the materials its primitives
wear, a face map and the places things attach. Each is an asset with its own editor;
`*.character.ron` is the list that says which ones make up *this* character, so a scene names one
file and gets the whole person.

Every field but `model` is optional, and a file naming only a model behaves exactly like a `Gltf`
mesh with an animator — which is what let the pieces arrive milestone by milestone without any
file written earlier needing to change.

`materials` is keyed **by the glTF material's name**, not by primitive index, so a character file
survives a re-export that reorders the primitives, and the same skin material file serves every
character whose body material is called `Skin`. The name looked up is the one the *current
variant* resolves to, so swapping an outfit re-resolves the map.

`recipe` is the one field `references()` deliberately leaves out: a `*.creator.ron` is what a
character was made from rather than part of one, so the cook keeps it out of the pack and a baked
character can ship without its source.

## Consequences

**Measured.** 100 test humans at 1080p on the RTX 4070 cost 2.67 ms of GPU time with shadows,
ambient occlusion and TAA (`cargo run --release -p ackee_render --example crowd`), where the test
human is 150 joints over six primitives and five materials with four morph shapes open on every
face. Six primitives means **six dispatches** for the whole crowd. The example prints its own
numbers and takes `--no-gpu-skinning` and `--downlevel`, so the comparison is a flag rather than a
memory.

**Vertex colours are imported, exported and cooked, and not yet shaded.** `COLOR_0` survives the
whole asset path and the renderer's vertex layout has no colour member.

**Blendshapes were the Full tier's, and are not any more.** The morph tables are built where the
skinning pass exists; where it does not, the shapes are applied in the vertex shader instead. That
was written here as unbuilt and was built in the same phase, by
[ADR 0043](0043-skin-eyes-hair-and-cloth.md): a morphing mesh on Downlevel applies its **eight
largest-weighted** shapes from a per-mesh delta texture, so a face moves there. What a Downlevel
device still does not get is *every* shape at once, which for an ARKit face at rest or talking is
usually no shapes at all.

**Posed copies are outside two other systems.** `ackee_asset::meshlets` refuses a skinned mesh
and a posed copy never takes the GPU-driven path, because the meshlets in the arena describe the
mesh as it was uploaded and the copy is that mesh somewhere else in a different shape — the
meshlet path needs a motion pre-pass over the posed clusters first. The voxelizer reads a mesh's
vertices without its joints, so **skinned meshes stand still in the voxel clipmap**. Neither shows
up as an error; both show up as a character the GPU-driven path skips and a character that lights
the room from its bind pose.

**Character loading is synchronous.** `ackee_asset::AssetLoader` exists and the character spawn
path does not use it: the game plugin loads while spawning, which is what keeps replays and
screenshots frame-exact. Asynchronous loading under a memory budget is unbuilt, and so are skinned
levels of detail produced by the simplifier — a character's LOD *list* works and is tested, but the
levels are authored rather than generated. (The character creator has its own weight-preserving
simplifier; see [ADR 0044](0044-faces-capture-and-the-character-creator.md). *Update 2026-12-08:* since Phase 75f
the import also generates skinned levels, [ADR 0119](0119-textures-and-meshes-for-small-cards.md).)

**Two more component types on a character entity.** `MeshParts`, `MorphWeights` and the skinning
pass's per-entity records are all keyed by entity, and everything that respawns an entity — hot
reload, the editor's world sync, a scene reload — drops the posed copies with it. The pass notices a
mesh replaced under a key and frees the old range rather than posing into it.

## Alternatives considered

- **Material slots on `MeshRenderer`.** The tidier shape, and about ninety edit sites away, every
  one of which would have to be read to say what it already says. `MeshParts` beside it is two
  components where the data model wants one, and it is the reason nothing else in the renderer
  moved.
- **Normalising the second skin's bind matrix away**, or refusing the file. The difference *is* the
  data: it is what places clothes modelled around a posed body. An alias joint costs one more
  joint per disagreement and puts the coat where the artist put it.
- **Truncating a deep skeleton, as before.** It is silent, and it is silent in a way that looks
  like a rigging bug rather than an engine limit. An error that names the count is one line and
  ends the hunt.
- **A third render tier for skeletons between 192 and 256 joints.** Tiers are expensive — every
  feature has to state its behaviour in each — and the answer here is one clamp and one warning.
  The Downlevel device poses what fits.
- **Quantizing inside the encoder.** Then the cooked file is lossy by construction, `ackee parity`
  can never compare a pack against loose files byte for byte, and "what did the cook change" has
  no answer short of decoding both. Quantizing as a separate, explicit, idempotent pass over the
  model and an encoder that only ever writes short what is already short keeps that comparison
  possible, which is what the whole parity suite rests on.
- **Turning `compress_animations` on by default.** Half a millimetre is below what anybody sees.
  It is still lossy, and every sample in `samples/parity.toml` would stop matching itself.
- **Skinning per view, as before.** Seven deformations of the same character in a frame with a
  pre-pass, four cascades and two shadowed lights — and a ray query that can read none of them.
- **A second arena copy for motion vectors.** The straightforward way to get last frame's posed
  positions, at the price of doubling the arena a crowd occupies. The pre-pass wants three floats
  a vertex; two small alternating buffers are what it wants and nothing more.
- **One dispatch per character.** A hundred `dispatch_workgroups` calls and a hundred bind-group
  offsets for work that is one instance table away from being one call. It is still reachable —
  `Renderer::set_skinning_group_limit(1)` is how the crowd test proves the two agree.
- **Recomputing bounds from the posed vertices.** They are on the GPU, and reading them back is a
  stall a frame. Per-joint spheres are computed once at upload and moved by the palette.
