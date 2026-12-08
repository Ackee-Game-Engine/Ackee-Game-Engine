# ADR 0035: Static geometry is culled and drawn by the GPU, one meshlet at a time

- **Status:** Accepted; amended by [ADR 0036](0036-virtual-geometry.md)'s Phase 28g amendment (mesh
  dispatches laid out as a two-dimensional grid), [ADR 0064](0064-rooms-and-portals.md) (a hidden
  room's static draws are left out or marked for the sun only on the CPU) and
  [ADR 0065](0065-the-geometry-arena-has-one-owner.md) (the arena, not `GpuMesh`, keeps the meshlet ranges)
- **Date:** 2026-09-17

## Context
Phase 17: every static `MeshRenderer` moves onto a GPU-driven meshlet pipeline with per-meshlet
frustum, cone and occlusion culling.

Until now the CPU decided what to draw. Each frame it walked every `MeshRenderer`, tested its
bounds against the camera frustum and again against each shadow view, sorted what survived by
pipeline, material and mesh, and issued one instanced draw per equal run. That is a good answer
while the unit of decision — a whole mesh — is roughly the size of a decision worth making.

A warehouse breaks that. Twenty thousand crates, drums and pipe bundles are twenty thousand
frustum tests before the first triangle, and the test's verdict is nearly worthless: a crate
sitting in the aisle ahead is *in* the frustum, and so is the crate behind the racking that
hides it, and so is the back half of the crate in front. The CPU has no cheap way to know about
either, so the GPU draws them. Meanwhile four shadow cascades each repeat the whole walk.

Three things follow from that, and they are the whole phase:

1. The decision has to get smaller than a mesh. A cluster of a hundred-odd triangles can be
   tested against the frustum, tested against the viewer for backfacing, and tested against
   what is already in front of it.
2. The decision has to move to the GPU, because there are now a million of them a frame.
3. If the GPU decides, the GPU has to be able to issue the draw, which means indirect arguments
   it wrote itself.

## Decision

### Meshlets are cooked, not built at load (`ackee_asset::meshlets`)
A mesh is split into meshlets of at most **64 vertices and 124 triangles**, each with local `u8`
indices, a bounding sphere and a normal cone. The split is a recursive binned surface-area
heuristic over triangle centroids, using the same `ackee_core::spatial::sah_split` the bake
BVH uses — the partitioner moved there rather than being written twice. Leaves that still fit
are merged with their neighbours while they fit, so the count comes out near the floor the
limits allow rather than at whatever the recursion happened to stop at.

Cooked models are version 5 and carry the tables; a loose glTF file builds them at import, so
the editor and a packaged game agree. The build is deterministic: the same mesh gives the same
meshlets on any machine and any thread count, which is what keeps replays and parity screenshots
byte-identical.

Skinned meshes do not get meshlets. Their vertices are posed by a palette the vertex shader
reads, so a meshlet's bounding sphere would describe the rest pose and cull the character
wherever the animation had moved it.

### One arena, two readers (`ackee_render::geometry`)
Phase 16 put every mesh's vertices and indices into a `GeometryArena` for the ray scene to read.
The meshlet tables — descriptors, the vertex-index table, the packed triangle bytes — are three
more regions of the same arena, allocated from the same free list and grown the same way. A
`GpuMesh` records its meshlet range beside its vertex range.

This is the reason the arena was extracted from `ray_scene.rs` into a module of its own: it now
has two readers that turn on independently. A device with `gpu_driven` and no ray queries fills
it, and so does the reverse.

### Capabilities, not a tier
`RenderCaps::gpu_driven` and `RenderCaps::mesh_shaders` are capability axes on top of Full, like
`ray_query` — never a third tier. `gpu_driven` wants compute, storage buffers and indirect
draws; `mesh_shaders` wants `EXPERIMENTAL_MESH_SHADER` and the recommended minimum limits.
`ACKEE_GPU_DRIVEN=off` and `ACKEE_MESH_SHADERS=off` force each fallback, and the Downlevel tier
clears both — its object matrices live in uniform chunks, not a storage buffer, so there is
nothing for a cull to read.

### The cull is one pass, and every view shares it
Each frame the renderer uploads one instance list: object index, meshlet range, material, bucket.
Two compute passes follow.

`cs_instance_cull` tests each instance's bounds against one view's frustum and appends the
survivors to a scratch list. `cs_meshlet_cull` takes one workgroup per surviving instance and
tests its meshlets: frustum, then the normal cone, then the depth pyramid. What lives is
appended as an `(object, meshlet)` pair into a bucket keyed by (pipeline, material), and the
bucket's indirect arguments are incremented in place.

Both passes run once per view — the camera, then each shadow cascade — over the same instance
list, with the view's own block of the scratch buffer, its own block of counters and its own
buckets. That is the whole of "shadow and pre-pass views run the same culling": there is no
second code path, only a second uniform.

**Nothing GPU-driven is culled on the CPU at all.** This is not an optimization, it is a
correctness requirement, and it cost a day to learn: while driven draws were being filtered by
the *camera* frustum before the shadow views saw them, a roof outside the view cast no shadow,
and the DDGI light-leak test caught it. A draw the GPU drives is offered to every view, and
every view culls it for itself.

### Two paths, one cull
Where the adapter has mesh shaders, a bucket is drawn with `draw_mesh_tasks_indirect` and one
mesh workgroup per surviving meshlet, emitting the same `VertexOut` the vertex path interpolates,
so `fs_main`, `fs_masked` and the shadow and motion fragment stages are shared verbatim.
Everywhere else the same bucket is drawn with `draw_indirect` over 372 vertices per meshlet
(124 triangles' worth, padded with degenerates), whose vertex shader fetches through the
triangle table by `vertex_index`.

**There is no task shader.** The plan had one testing bounds and cones and launching mesh
workgroups, which is the textbook shape. Built that way, the task shader did the culling for the
camera view and the compute cull never ran, so the pre-pass drew nothing, the depth pyramid was
built from an empty depth buffer, and occlusion culling dropped nothing — the mesh-shader path
quietly had no occlusion culling at all, and no test could see the difference because the image
was right. Removing it makes the compute cull the single source of truth for both paths and
makes "the two paths agree" a property rather than a hope; `tests/meshlets.rs` asserts it to a
mean error of 0.

### Occlusion in two phases, against last frame's depth
A depth pyramid (`hzb.wgsl`) is reduced from the previous frame's depth buffer, each level
holding the *furthest* depth of its four sources, so a test against it is conservative. A
meshlet's world sphere is projected into the pyramid's view, the level whose texel covers the
projected rectangle is read, and the meshlet is dropped if it is behind what is there.

Because the pyramid is a frame old, a meshlet that has just become visible would pop in a frame
late. So the cull runs twice: the first pass tests against the pyramid as it stands and defers
what it rejected into a list; the pyramid is rebuilt from the depth that pass just drew; the
second pass re-tests the deferred list against the fresh pyramid and draws what is now visible
into the same targets. Nothing visible is dropped, and `occlusion_culling_drops_nothing_visible`
holds the renderer to it.

Shadow cascades do not test occlusion. There is no depth for them to test against that is not
the shadow map they are about to write.

## Consequences

**The camera views got much faster and the shadow cascades got slower.** On the warehouse
fly-through at 1080p on an RTX 4070 the forward pass goes from 4.03 ms to 1.52 ms and the depth
and motion pre-pass from 3.90 ms to 1.42 ms — 2.7× each — while the four shadow cascades go from
5.69 ms to 10.67 ms. Total GPU time is 13.99 ms on the vertex path and 14.43 ms on the mesh-shader
path: a wash. `docs/perf.md` has the table.

The reason is in the numbers the cull reports. Per view, the camera keeps about 54,000 meshlets
of 1.2 million offered; the cascades keep 12,000, 60,000, 293,000 and 1,166,000. The far cascade
covers the whole warehouse, so per-meshlet culling buys it nothing at all, and it pays the
per-meshlet overhead anyway. Where culling has something to find, the meshlet path wins by a lot;
where it has nothing to find, an instanced draw through fixed-function vertex input is still the
better instrument.

**This geometry is close to the worst case for meshlets.** The warehouse's props are flat-shaded
boxes and slats: four vertices a face and no sharing between faces. The cook reports 5,684
meshlets over 142k triangles — 25 triangles a meshlet against a limit of 124, because the vertex
limit binds first and the triangle limit never does. A smooth mesh gets four or five times as
much work out of the same cluster. Phase 18's simplification and re-clustering is the answer to
this, not a tuning knob here.

Two tunings were tried and measured worse, and are recorded so they are not tried again:

- **128-vertex meshlets.** Halves the count on this geometry, and made the frame half again
  slower. A mesh shader's output is allocated on chip from `max_vertices` and `max_primitives`,
  so a wider meshlet means fewer workgroups in flight. Fewer, fatter clusters is the wrong trade
  on hardware that schedules them 64 at a time.
- **A position-only vertex table** for the depth-only passes: twelve bytes a vertex instead of
  an arena vertex's fifty-six. No measurable gain — these passes are not bound by attribute
  fetch — against a binding, a region, a second layout and a second bind group.

**The compute path is a fallback, not a peer.** It costs 27.08 ms on the same frame, almost all
of it in the cascades, because 372 vertex invocations per meshlet is the price of not having a
mesh shader. It is what a Full GPU without `EXPERIMENTAL_MESH_SHADER` gets, and it renders the
same image; it is not what the phase is for.

**Two paths have to stay identical, and one test says they do.** `the_two_gpu_driven_paths_agree`
compares them at a mean error of 0.000, `the_meshlet_path_draws_what_the_vertex_path_draws` holds
the meshlet path to 0.695 levels of the vertex path, and `the_downlevel_tier_is_untouched` checks
that none of this reached the tier that cannot run it.

**Layout rules are load-bearing.** The indirect-argument struct ends in three scalar pad words
rather than a `vec3<u32>`, because WGSL gives `vec3<u32>` 16-byte alignment and the struct would
be 48 bytes on the GPU against Rust's 32 — every bucket past the first read its neighbour's
arguments. The comment saying so is in `meshlet_cull.wgsl` and should stay there.

**The cull binds exactly eight storage buffers, which is the Full tier's floor and leaves no
headroom.** WebGPU promises eight per stage, `RenderCaps::FULL_STORAGE_BUFFERS` is what the tier
is detected against, and the cull's bind group is eight. A ninth table is not a tuning decision,
it is a tier change — which is why the position-only vertex table above could not have stayed
even had it measured faster. Two things follow and both were learned by breaking them. The
device has to be *built* to eight: `RenderCaps::detect` answers from the adapter, and a device
built to wgpu's downlevel default of four while the caps say `gpu_driven` is a validation error
waiting for the first frame that culls. And the caps have to narrow to the device afterwards —
`RenderCaps::gpu_driven_limits`, beside the feature checks that were already there.

**The arena is not only for rays any more.** Its buffers carried `BLAS_INPUT`, a ray-tracing
usage a device without the feature refuses outright. That was true while the ray scene was its
only reader; it stopped being true here, and a Full-tier device without ray queries could not
create the arena at all. The flag now follows the reader: vertices and indices ask for it where
something builds a BLAS from them, and the meshlet tables never do, because nothing traces a
meshlet.

**wgpu's usage scopes shape the buffers.** A compute pass cannot both write a buffer as
read-write storage and dispatch indirectly from it, so the dispatch arguments live in their own
buffer, and the mesh-shader path's workgroup counts are written by the cull's `append` as it goes
(`atomicAdd(&tasks[bucket * 3u], 1u)`) rather than copied out of the indirect draws afterwards.
Copying covered the camera view only, which is why every cascade dispatched nothing and the
building cast no shadow.

## Alternatives considered

- **A task shader doing the culling**, as the plan had it. See above: it silently replaces the
  compute cull for whichever view it runs in, and takes occlusion culling with it.
- **Keeping the cascades on the vertex path** and driving only the camera views, which the
  measurements say would be about 4 ms a frame better on this scene. It also means a mesh is
  culled twice by two different rules, the CPU caster walk stays, and every future per-view
  feature has to be written twice. The phase is called GPU-driven rendering; a cascade that is
  not is a fork in the road that never closes. The number is in `docs/perf.md` for whoever wants
  to reopen it with Phase 18's geometry in hand.
- **Culling meshlets by cone in the shadow cascades.** A directional light has a direction, so
  the cone test is well defined for it, and it would drop roughly half of every cascade. Shadow
  casters are drawn from both sides on purpose: a cluster whose triangles all face away from the
  light still writes the depth the far side would, and dropping it lets light through a wall.
- **A visibility buffer.** Shade once per pixel, which is what a million clusters a frame is
  usually reaching for. It is also a deferred renderer inside a forward one, and Phase 18 builds
  it deliberately, with a software rasterizer for the clusters that need it.
- **Building meshlets at load time** instead of cooking them. It keeps the asset format still and
  costs a second or two per scene load. Cooking them makes them content — deterministic, hashed,
  reported by `ackee cook`, and inspectable — and Phase 18 needs them to be content anyway.
- **meshoptimizer.** The obvious library, and a good one. `ackee_asset` has no C dependencies and
  builds for wasm; the SAH partitioner was already in the tree for the bake BVH, and sharing it
  cost less than binding to a library would have.
