# ADR 0033: The ray scene, and reflections traced through it

- **Status:** Accepted; amended 2026-10-03 by [ADR 0077](0077-opacity-micromaps.md) (Phase 28h: opacity micromaps)
- **Date:** 2026-09-17

## Context
Phase 16: reflections traced against the scene on GPUs with ray queries, and acceleration
structures Phase 13's probes and Phase 18 can trace.

Phase 13 gave smooth surfaces a screen-space trace with the reflection probes and the
prefiltered sky behind it. That answers most of a frame and cannot answer the rest: what is
behind the camera, what is off the sides of the frame, what is behind the surface doing the
reflecting. A mirror is exactly the case it fails at.

Ray queries change what a shader can ask, not how the frame is put together. The renderer is
still forward, so [ADR 0031](0031-screen-space-reflections.md)'s reasoning still holds: there is
no G-buffer, and nowhere to composite reflections after the forward pass without counting the
environment's specular twice. The traced reflections go where the screen-space ones go — before
the forward pass, read in the one place the shading works out its specular.

What is new is that a ray has no draw call behind it. The forward pass knows what it is
drawing: a mesh is bound, a material is bound, the vertex shader interpolated the normal. A ray
comes back with an instance, a primitive and two barycentrics and nothing else. Everything a
hit needs has to be reachable from those numbers, through one bind group, for every mesh and
material in the scene at once.

## Decision

### The ray scene (`crates/ackee_render/src/ray_scene.rs`)
One bind group, bound as group 1 by every pass that traces (`common/ray_scene.wgsl`):

- **A geometry arena.** Every mesh's vertices and indices are appended a second time into two
  storage buffers. The mesh goes on drawing from its own vertex and index buffers; the arena is
  what a BLAS is built from and what a hit reads its normal, tangent and UVs through. Ranges
  come from a free list, so replacing a mesh reuses the space the old one had. Vertices are the
  engine's own 56-byte layout, read as a flat `array<f32>`: a WGSL struct of that layout would
  be padded to 64 and stop matching the buffer a BLAS is built from.
- **A material table**, indexed by the material handle's slot, and every texture in one
  partially bound `binding_array` indexed by the texture handle's slot. A hit reads its
  material by index rather than by bind group. Handle slots are stable while a handle is live,
  so a freed material is zeroed rather than shifting every material after it.
- **A ray-object buffer**, indexed by the TLAS instance's custom index: the arena offsets, the
  material slot, two flags, and the object's previous model matrix for the denoiser.
- **The structures.** A BLAS per mesh, built once and again when the arena reallocates under
  it; a TLAS rebuilt each frame from the meshes within the reflection distance, in the camera's
  view or not, because a mirror shows what the camera cannot.

Three things move and need more than that:

- **Skinned meshes** get an arena range keyed by their *entity*, not their mesh — two characters
  sharing a robot are in different poses — filled each frame by a compute pass that blends the
  joint palette the vertex shader would have used. The structure over it allows updates, so
  every frame after the first refits.
- **Terrain tiles** get one flat 65² grid each, every fourth height sample, written when the
  tile streams in and again when its heights are edited. Every tile shares one index range; a
  hole collapses its samples onto the tile's corner so the triangles touching it have no area.
- **Foliage** joins as ordinary instances of each layer's coarsest level of detail, for layers
  that cast shadows. That flag is the line between a tree and a blade of grass: a layer nobody
  bothered to shadow would cost a structure per patch to reflect as a smear of noise. Reflected
  trees stand still, since the wind is a vertex-shader effect the arena has no copy of.

### The reflections (`crates/ackee_render/src/ray_reflections.rs`)
Three compute passes at the traced resolution, half the frame's by default:

1. **Trace** (`ray_reflections.wgsl`). A pixel takes its surface from the depth and normal
   pre-pass, samples the visible normal distribution of its GGX lobe with a Halton point indexed
   by the frame counter and hashed by the pixel, and traces one ray. A hit is shaded with the
   main light behind a shadow ray, the extra directional lights, the point and spot lights, and
   the probes or the sky; a miss reads the sky. It writes the radiance, the hit distance and the
   *hit point's* motion on screen.
2. **Temporal** (`ray_denoise.wgsl`). The frame is blended into the history reprojected through
   that motion — not the surface's, because a mirror's image moves with what is in it — clamped
   to the mean and variance of this frame's neighbourhood, which is what throws the history out
   at a disocclusion without having to detect one.
3. **Spatial**. An à-trous pass whose radius grows with roughness and narrows as a pixel
   accumulates frames, with depth and normal edge stops.

The shading reads the result in place of the prefiltered environment's specular, through the
same split-sum BRDF, and Phase 13's screen-space trace fills the pixels the trace skipped, with
the probes and the sky behind both. A surface rougher than `max_roughness` (0.8 for the traced
path) is left to the probes and the sky, which say the same thing there for a fraction of the
cost.

### Where the capability sits
`RenderCaps::ray_query` is an axis on top of Full, like compressed textures, never a third tier.
A feature that uses it says what it does without it, and the Downlevel output is untouched.
`ACKEE_RAY_TRACING=off` and `Renderer::set_ray_tracing(false)` take the fallback on a GPU that
traces; the switch does not change the capability, so the layouts and shaders stay as they were
built and frames simply stop tracing — which is what makes the fallback comparable byte for
byte with the Phase 13 frame.

### The probes
Phase 13's probe update has a second shader (`probe_rays_traced.wgsl`) that traces the scene
instead of marching the voxel clipmap. The probes' shape is unchanged — the same directions,
the same rotation, the same ray texture — and where it runs the clipmap is not built at all,
unless the game asks for it, the Voxels debug view shows it, or reflection probes still trace
it. Against the same CPU path tracer the traced probes land within 3% everywhere where the
marched ones were 9 to 14% out.

## Consequences

**What this buys.** Reflections that show what is not on the screen: behind the camera, off the
frame, behind the surface. Probes that meet triangles rather than an approximation of them, for
less work than building the approximation. And a ray scene Phase 18's virtual geometry can build
its own structures into.

**What it costs.**

- *A second copy of the geometry.* (*Update 2026-12-08:* since Phase 33a the arena is the only
  copy and meshes draw from it.) The arena duplicates every mesh's vertices and indices, plus
  a per-entity copy for each skinned character and a 65² grid per resident terrain tile.
- *A wider pre-pass.* The depth and motion pre-pass writes a third target — the octahedral
  shading normal and the roughness — which means the material is bound for every pre-pass draw
  and not only the masked ones. Terrain writes its height-field normal and a roughness of 1:
  blending eight splat layers is the forward pass's work and would double the cost of a pass
  that exists for depth, so ground keeps the probes and the sky.
- *A traced terrain hit shades as one plain rough surface*, for the same reason. A reflection of
  the ground is right about where the light goes and wrong about the colour of the grass.
- *One bounce.* A ray that meets a mirror is shaded with the probes and the sky, not with a
  second ray, so two mirrors facing each other show one reflection and then the room. A tunnel
  of mirrors is what a path tracer is for.
- *Lighting what the camera cannot see is O(lights).* Inside the camera's frustum a hit reads
  the cluster grid; outside it there is no grid, and the frame's lights are walked instead. The
  plan was to light nothing out there, and a room lit by one lamp showed what that costs — the
  probes held four fifths of the light the path tracer found.
- *Seventeen sampled textures.* The traced reflections are a seventeenth entry in the frame bind
  group, and a WebGPU-class GPU is promised sixteen. The binding follows the capability rather
  than the tier, and the device raises its sampled-texture and storage-buffer limits where ray
  queries exist — which is a desktop card on Vulkan or D3D12, where the adapter has far more.
- *Parity is same-machine only.* The traversal order inside a structure is the driver's
  business, and two drivers may commit different hits at a shared edge.

**Portability.** Vulkan and D3D12 both trace. wgpu 30's D3D12 backend implements DXR, but ray
queries are Shader Model 6.5 and wgpu compiles HLSL with FXC unless DXC is there to be found;
FXC stops at Shader Model 5.1, so an adapter with raytracing tier 1.1 reports the feature
missing and the backend gets the blame for the compiler's limit. Shipping `dxcompiler.dll` and
`dxil.dll` beside the binary is enough: wgpu's default `Dx12Compiler::Auto` loads them and
falls back to FXC. (wgpu can also link DXC statically, which would save shipping the two files;
that wants Visual Studio's ATL component to build and is not done here.) Metal has no
implementation. *(Update 2026-12-08: wgpu's Metal backend now offers ray queries on Apple GPUs that
support them.)* The check is the adapter's
own answer rather than a backend list, so none of this is a special case; what the engine adds
is `RenderCaps::why_no_ray_query`, because "this card cannot trace" and "this build cannot
compile the shader" are the same silence otherwise.

## Alternatives considered

- **A G-buffer for the traced reflections.** It would make the trace's job easier — the surface
  is there to read — and it is a deferred renderer's answer to a forward renderer's question,
  the same one [ADR 0031](0031-screen-space-reflections.md) turned down. The pre-pass's normal
  and roughness target is the fraction of a G-buffer this actually needs.
- **A BLAS per mesh built at cook time.** An acceleration structure is a driver's private
  format; there is nothing to cook.
- **Rebuilding every BLAS each frame** instead of refitting the skinned ones. Simpler, and a
  character's structure is the one thing in a frame that is rebuilt at all — a refit keeps the
  tree the first build worked out and only moves its boxes, which costs a fraction and grows
  slowly worse as the pose drifts from the one it was built in.
- **Keeping the voxel clipmap under the traced probes.** It would have been one fewer path to
  maintain. It is also four fifths of Phase 13's GI cost, spent building an approximation of a
  scene the structures already describe exactly.
- **A ray-tracing pipeline** (`EXPERIMENTAL_RAY_TRACING_PIPELINES`) rather than ray queries in a
  compute shader. Pipelines bring a shader binding table and a dispatch of their own, which buys
  divergence handling a reflection pass with one material system does not need.

## Amendment: opaque geometry and opacity micromaps (Phase 28h, 2026-10-03)

**A mesh's BLAS is keyed by the mesh and what it is built as**, not by the mesh alone: an opaque
material's instances trace a structure whose geometry is marked `OPAQUE`, so a ray commits a hit
on a wall without the candidate loop; a masked material's trace the unmarked structure as before,
alpha tested at every candidate; and a masked mesh with an **opacity micromap** baked from its
alpha traces a structure built over the micromap, where the traversal decides the
micro-triangles the bake could and only the rest reach the alpha test. The shadow ray at a traced
hit stops at the first hit that counts. Until then every structure was built unmarked and shared
between the materials a mesh is drawn with, and the shader confirmed each candidate of an opaque
material as soon as the traversal handed it over.

None of it changes an answer: step 0's frames are byte-identical to the shared structures', and
the micromap's bake is conservative, so the reflections and the probes are the alpha test's ray
for ray. The bake, the side-car the cook writes, the raw builds on Vulkan
(`VK_EXT_opacity_micromap`) and D3D12 (DXR 1.2, with the patched wgpu-hal and naga), the
fallback and the measurements are [ADR 0077](0077-opacity-micromaps.md).
