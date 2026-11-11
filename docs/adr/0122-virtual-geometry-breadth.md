# ADR 0122: Virtual geometry everywhere — materials, wind, canopies and one 64-bit pass

- **Status:** Accepted
- **Date:** 2026-10-27
- **Phase:** 86 ("Virtual Geometry Breadth")
- **Amends:** [ADR 0036](0036-virtual-geometry.md)

## Context

Phase 18 drew opaque, static, single-sided models of one material through a cluster DAG
(ADR 0036), and its compute rasterizer shipped off because nothing measured it paying. Unreal
draws foliage, skinned meshes and displaced surfaces through Nanite. Phase 86 asks for the same
breadth: several materials and cut-out ones (86a), wind (86b), skinned clusters (86c), canopies
measured against Phase 77a's impostors (86d), the software rasterizer again with 64-bit atomics
(86e), and displacement measured first (86f).

Two things shaped every decision. **Three tables are all a pass can add**: the traversal binds
eight storage buffers and needs all of them, the raster's vertex stage six and the resolve's
fragment stage five beside the lighting group, so anything per-material or per-instance has to
ride in a record a pass already reads. And **the vertex path is the reference**: everything a
cluster does is held to the same triangles drawn as an ordinary mesh, in tests, within a stated
tolerance.

## Decision

### A material slot per cluster, and the buckets ride in the instance (86a)

The DAG already kept materials apart — a cluster is one material's triangles (`Part::material`)
— but the resolve shaded every pixel of an instance with the instance's one bucket. Now each
instance record carries a **bucket per material slot** (eight, 16 bits each, in a `vec4<u32>`)
and four **slot masks** (cut out, two-sided, swaying, casting no shadow), and a pixel's bucket is
its cluster's slot's. `InstanceGpu` grows from 64 to 96 bytes; no table, no binding.

`MAX_VIRTUAL_MATERIALS` is eight: a cluster whose material index is past the last draws with the
last, and a model's slots are `max(cluster.material) + 1`. The engine hands a model of several
materials its materials by glTF index, and the entity's own material stands for the first
primitive's slot (`Renderer::upload_virtual_model`'s `entity_slot`) — exactly what the vertex
path's entity and its `MeshParts` draw. A model of one material hands over none and draws as it
always did.

### Cut-out and two-sided clusters get a bin of their own

A masked material has to be tested where the visibility buffer is written, which means the
material bound in the raster — and the raster's whole point is that it binds none. So the
traversal sorts a third bin: the **material bin**, the clusters of cut-out slots (and, in a
camera view, two-sided ones). It is drawn **a bucket at a time** with the material bound; every
pass walks the bin and keeps only its own bucket's clusters, which costs early exits per other
bucket and is the right trade while a scene's cut-out materials are few. Cut-out clusters never
go to the software bin, and neither cut-out nor two-sided ones are cone-culled (the meshlet
path's `cone_cullable` rule). In a cascade the material bin holds only cut-out slots — a cascade
draws both faces of everything already — and a slot that casts no shadow is left out of the
cascades, which virtual geometry could not do before.

The bin is drawn by a vertex pipeline (`vs_vg_raster_material`) and, where the frame's raster is
the mesh one, by mesh shaders for a template material's bucket (`ms_vg_raster_material`). The two
write **byte-identical** visibility buffers (tested). A graph material's bucket takes its own
graph's vertex pipelines: the masked graph is compiled a second time with `GRAPH_DEPTH_PASS`, as
its shadow already was, and not yet into the mesh raster.

**Material graphs draw on clusters through their graphs.** A registered graph builds, beside its
other pipelines: the resolve (`virtual_raster.wgsl` with `MATERIAL_GRAPH`), the pre-pass (with
`GRAPH_DEPTH_PASS`, since it binds no frame), and a masked graph's two material-bin rasters and
its cascade. ADR 0117's "virtual geometry's resolve shades with the templates' shaders" no longer
holds. The leaf template drawn as its own graph renders identically on clusters.

**Measured against the vertex path** (`tests/virtual_geometry_breadth.rs`, Vulkan, RTX 4070,
both rasters): forty two-sided leaf cards cut out of a 64² texture differ from the same cards on
the vertex path by **0.042 levels per channel and 0.000% of pixels by more than 24** (tolerance:
1.5 levels and 1%); their shadow on a floor by **0.022 levels, 0.004% of pixels** (tolerance:
1.5% of pixels), and the same cards drawn opaque throw a far darker shadow, so the cascades are
cutting the leaves out; a model of three parts and three materials, its entity's material in
the first part's slot, by **0.030 levels** (tolerance 1.0).

**The deferred pipeline (ADR 0069) still falls back to forward** for a frame with virtual
geometry. A G-buffer resolve is `fs_vg_resolve` calling `surface_inputs` and `gbuffer_out`
instead of `shade_lit`, but it also needs the deferred pass's targets bound in the resolve's pass
and its ordering against the decals and the weather, which is the deferred pipeline's plumbing
rather than this phase's. Recorded as follow-up.

### Wind leans clusters exactly, and the traversal culls where the wind put them (86b)

A swaying material's slot leans its vertices by **the vertex path's arithmetic in its order**
(`vg_sway_factor`, `vg_sway` beside `wind_sway`): in the raster (vertex, mesh, material bin), the
cascades, the resolve's reconstruction, the compute rasterizer, and the pre-pass, whose velocity
takes last frame's matrix and last frame's sway time so the waving is motion. A slot that does
not sway is placed by the same product of matrices as before, so its bits are its old bits.

The traversal culls a swaying cluster at **the sphere the wind has leant it to this frame**: the
centre leans as a point does, and since the lean is the factor times a height clamped at zero,
no point of the sphere leans more than `|factor| × radius` further than its centre — an exact
bound, so nothing is culled more loosely than it has to be. The LOD sphere is not moved: it
decides how fine to draw, not whether, and moving it for one slot of a group and not another
would let two clusters of one group disagree, which is the crack ADR 0036 rests on avoiding.

"Vertex offset within bounds" is the sway: it is the only vertex offset the engine applies.
A material graph's world-position offset (ADR 0117, bounded at a metre) is generated but **no
path applies it yet**, the vertex path included; when one does, clusters take it through the
same bound (a sphere inflated by `GRAPH_MAX_OFFSET`). Measured: a two-metre banner in a gusting
18 m/s wind differs from the vertex path's by **0.014 levels**, and a card standing just outside
the frame that the wind leans a metre into it is drawn — and is not, with the bound taken out
(checked by running the test against a shader with the bound removed).

### Skinned clusters (86c): designed, not built

A skinned cluster needs its vertices' joints and weights in its page, carried through the
simplifier (whose collapse can place a vertex at an edge's midpoint, so weights blend), a
per-instance skinned copy of the pages a compute pass rewrites each frame (a cluster names an
asset's page, so two copies of one character would otherwise share a pose), and per-frame bounds
for the traversal (a cluster's rest-pose sphere says nothing once the arm is raised). Each is a
format change (`ACKVGEO` version 2), a renderer pass and a traversal change; together they are
larger than the rest of this phase, and Fogbound — the one game asking — draws its creatures with
the vertex path's GPU skinning at a cost no one has measured as a problem. The plan, for when
something does:

1. `ackee_geometry`: a `Skin` per vertex (eight joints, Phase 25's influences) carried through
   `simplify` as the other attributes are (the survivor's, or the blend at a midpoint), written
   into a page after the vertices; version 2 of the header says which pages have it.
2. The renderer: a skinned virtual instance owns a block of page-table entries pointing at slots
   of its own; a compute pass skins the asset's rest pages into them from the frame's palette
   (the same palette the vertex path's skinning reads), and writes each cluster's skinned
   sphere into a per-instance bounds block the traversal reads in place of the cooked one.
3. The traversal: a skinned instance's cluster spheres come from that block, and its LOD spheres
   are its group's skinned spheres, so the group invariant holds per frame.

### Canopies: measured, then built what won (86d)

`examples/canopy_bench.rs` plants the island's palm (`palm.glb`, 840 triangles of two-sided
cut-out fronds) 20,000 times over 900 m² and stands two metres up at a corner, 1920×1080, a
four-cascade sun. Four ways, GPU time per frame:

| | Vulkan | D3D12 |
|---|---|---|
| Foliage layer: three levels and 77a's impostor from 160 m | 1.684–1.775 ms (563–594 fps) | 1.914–1.930 ms (518–522 fps) |
| Virtual geometry out to 450 m, material bin by vertex shader | 1.854 ms (539 fps) | 2.026 ms (494 fps) |
| Virtual geometry, material bin by mesh shader | **1.540–1.562 ms (640–649 fps)** | **1.609 ms (622 fps)** |
| Virtual to 190 m, impostors past it | 1.961–2.082 ms (480–510 fps) | 2.189–2.362 ms (423–457 fps) |
| The foliage layer drawn as virtual geometry | **1.539 ms (650 fps)** | **1.609 ms (622 fps)** |

The first measurement had the clusters losing (their material bin went through the vertex
shader); the mesh-shader material bin was built because of it, and with it virtual geometry wins
on both backends — 13% on Vulkan, 17% on D3D12. The hybrid loses everywhere: it pays for the
traversal and for the impostors. The voxel far LODs Unreal 5.7 adds for its foliage were not
built: the impostors they would replace are already the slower half of the hybrid, and a
canopy's frond cards are disconnected, so the DAG's coarse levels keep a cluster a card — which is
what the 55,086 clusters for 3,963 palms are, and where a voxel or a card-merging far level would
pay if anything does.

What was built is **`FoliageLayerDesc::virtual_geometry`**: a foliage layer whose instances out to
its cull distance are drawn as that cluster DAG, with its first level's material, in place of its
levels and its impostor, on devices that draw virtual geometry (and by its levels on the rest).
The engine reads it from a foliage asset's `virtual_geometry: true`. The instances are offered to
the traversal at extraction, as virtual models without entities, in patch order, and the frame
they draw is byte-identical to the same models placed as entities (tested). They sway by their
material's `sway`, as a virtual model does, not by the layer's `wind_strength`.

**The CPU pays where the GPU saves**: the median frame was 1.0–1.5 ms *longer* with the palms as
virtual models (an object record and an instance record each, every frame) in the dev profile on
a machine shared with other builds. A GPU-bound scene wins; a CPU-bound one should measure.

No sample turns it on. The island's palms are a parity sample, and switching them changes its
frames, which is the owner's call after the final CI; the Veilwood is Fogbound's. Both are
recorded as open.

### The software rasterizer: one 64-bit pass, still off (86e)

The patched wgpu-hal and naga already carry `SHADER_INT64_ATOMIC_MIN_MAX` on Vulkan and on D3D12
(Shader Model 6.6, `InterlockedMax64`); ADR 0036's "wgpu 30 exposes none" was true of textures and
of the core WGSL, not of the feature. The renderer now asks for `SHADER_INT64` and
`SHADER_INT64_ATOMIC_MIN_MAX` (`RenderCaps::wide_atomics`), and where it has them the compute
rasterizer writes **one 64-bit word a pixel**: the depth's complement above the id's, so
`atomicMax` keeps the nearest depth and, at one depth, the lower id — the two-pass rule in one
pass. A cleared buffer is zero, "nothing": a depth in [0, 1] is never all ones. The clear is a
copy-engine `clear_buffer` and the merge reads the word. Byte-identical to the two passes on both
rasters (tested); no change to naga or wgpu-hal was needed.

Measured on `virtual_raster_bench --software` (ADR 0036's stress scene: 52,159 clusters in the
camera's cut, 1920×1080), the camera's raster — the hardware bin plus, where on, the software
bin and the merge:

| | Vulkan | D3D12 |
|---|---|---|
| Vertex raster, small bin by the hardware | 0.861 ms (1,162 fps) | 0.793 ms (1,261 fps) |
| Vertex raster, small bin in two 32-bit passes | 1.085 ms (922 fps) | 1.199 ms (834 fps) |
| Vertex raster, small bin in one 64-bit pass | **0.571 ms (1,753 fps)** | **0.603 ms (1,658 fps)** |
| Mesh raster, small bin by the hardware | **0.379 ms (2,639 fps)** | **0.378 ms (2,644 fps)** |
| Mesh raster, small bin in two 32-bit passes | 1.087 ms (920 fps) | 1.184 ms (844 fps) |
| Mesh raster, small bin in one 64-bit pass | 0.563 ms (1,776 fps) | 0.629 ms (1,589 fps) |

One pass halves the compute rasterizer (1.01 → 0.52 ms on Vulkan) and beats the vertex raster
drawing the small bin by a third. It does not beat the **mesh** raster, which every GPU in the
support matrix with 64-bit atomics also has except the RX 5000 series, and which `Auto` picks.
So `software_raster` **stays off by default**. A device with 64-bit atomics and no mesh shaders
(RDNA 1) is where it would win; none was measured, so turning it on there is left to a
measurement on one.

### Displacement: measured first (86f)

`ackee_geometry::displace` subdivides a mesh until its edges are short enough and pushes every
vertex along its normal by a height map, keeping the surface closed across UV seams (heights and
directions are taken per position, and a midpoint's position depends only on its two corners).
`examples/displacement_bench.rs` measures it against the paths there are today on the island's
rock and a ground close-up.

Four ways at 1920×1080 under a shadowing sun, the surface filling the frame from a couple of
metres (a 3 m rock, `rock_a.glb`'s 5,120 triangles, and a 6 m square of ground at head height),
the height being the albedo's luminance since the island has no height maps; four subdivision
levels and 6 cm of relief. GPU per frame:

| | Rock, Vulkan | Rock, D3D12 | Ground, Vulkan | Ground, D3D12 |
|---|---|---|---|---|
| The mesh and its normal map (today) | 0.649 ms (1,540 fps) | 0.810 ms (1,235 fps) | 0.570 ms (1,753 fps) | 0.710 ms (1,408 fps) |
| Parallax occlusion (`height_texture`) | 0.721 ms (1,388 fps) | 0.884 ms (1,131 fps) | 0.664 ms (1,505 fps) | 0.791 ms (1,264 fps) |
| Displaced, as a mesh (1.31 M / 2.10 M triangles) | 2.145 ms (466 fps) | 2.404 ms (416 fps) | 3.693 ms (271 fps) | 4.208 ms (238 fps) |
| Displaced, as clusters (5,084 / 4,782 drawn) | 0.746 ms (1,341 fps) | 0.924 ms (1,082 fps) | 0.605 ms (1,653 fps) | 0.711 ms (1,406 fps) |

Displacement drawn as clusters costs what parallax costs — 0.025–0.04 ms more on the rock,
0.06–0.08 ms less on the ground — and three to six times less than the same triangles as a mesh,
and it is geometry: the silhouette moves and the relief shadows itself, which parallax fakes and
cannot. What it costs is elsewhere: the rock's pages are 119 MB and the ground's 187 MB at four
levels (a twentieth of that at two), and cooking took 43 s and 82 s in the dev profile. So the
build is the cook-side function, `ackee_asset::virtual_geometry::build_displaced` over
`ackee_geometry::displace`; the model settings' `displacement` (a map, a scale and an edge length)
and the cook's cache key over them are the next step, and the terrain's own heightfield is not a
cluster DAG at all, so a terrain close-up takes it only as a placed model.

## Consequences

- `InstanceGpu` is 96 bytes, the traversal sorts three bins, `RasterUniform` carries the wind
  (320 bytes) and `CullUniform` the wind and the view's kind (304). The CPU mirror
  (`virtual_geometry_cpu.rs`) still describes the unswayed, opaque cut; the tests that compare it
  with the GPU use neither.
- A frame with virtual geometry and no cut-out, two-sided or swaying material draws the
  pipelines and the bits it drew before; the gallery's statues are all three not.
- Re-applied from bbd45557 (reverted by 3a85069d when the villa no longer needed it): the frustum
  test's radius scaled by the plane's normal, and the occlusion test reading a pyramid level's own
  size. A cluster crossing a side plane, or a rectangle at the right or bottom edge, was being
  culled. The gallery's regress baseline may move where a statue's clusters cross the frame's
  edge.
- New tests: `tests/virtual_geometry_breadth.rs` (eight), `ackee_geometry::displace` (four).

## Alternatives considered

- **A material table in a storage buffer.** The traversal has no binding left and the raster's
  vertex stage two; the instance record is read by every pass already.
- **Masked clusters in the hardware bin, skipped by the opaque pass.** One fewer bin, but the
  opaque pass would walk every cut-out cluster to discard it and each bucket's pass every opaque
  one; the bin costs a counter.
- **Moving a swaying cluster's LOD sphere.** It is exact for the slot and cracks the group.
- **A hybrid canopy (clusters near, impostors far).** Measured slower than either alone.
- **Turning the software rasterizer on where it beats the vertex raster.** Every such GPU in the
  matrix that was measured has mesh shaders, which beat it.
