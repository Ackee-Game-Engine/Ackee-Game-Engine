# ADR 0077: Opacity micromaps for alpha-tested geometry in the ray scene

- **Status:** Accepted (Phase 28h)
- **Date:** 2026-10-03
- **Amends:** [ADR 0033](0033-ray-scene.md) (*Amendment: opaque geometry and opacity micromaps*)

## Context

The ray scene ([ADR 0033](0033-ray-scene.md)) traces the reflections, the dynamic probes' rays
and the shadow rays at their hits with inline ray queries, and alpha tests a masked material at
every candidate hit: the traversal stops, `ray_alpha_passes` in `common/ray_scene.wgsl` reads the
triangle's UVs, samples the base colour's alpha at mip 8 and confirms the hit or lets the ray go
on. Two things made that the slow path for everything:

- **Every structure was built non-opaque.** A mesh's BLAS was shared by every material it is
  drawn with, so no geometry was marked opaque, and every hit on a wall went through the same
  candidate loop as a leaf — confirmed at once by the shader, but only after the traversal had
  stopped for it.
- **Foliage is mostly candidates.** A ray through a canopy meets several leaf cards, and each is
  a candidate the shader has to answer from a texture read.

DXR 1.2 (raytracing tier 1.2, Shader Model 6.9, the Agility SDK 1.619) and
`VK_EXT_opacity_micromap` both let a BLAS carry an **opacity micromap**: each triangle subdivided
`4^level` times along its barycentrics, each micro-triangle marked opaque, transparent,
unknown-opaque or unknown-transparent, read by the traversal itself. NVIDIA's Ada and Blackwell
GPUs have them on both APIs; the RTX 4070 the engine is measured on reports them on both.

wgpu 30 has no API for micromaps on either backend, and none for marking a TLAS instance opaque.

## Decision

### Step 0: opaque geometry is opaque

A mesh's BLAS is keyed by the mesh **and what it is built as** (`BlasKind`: opaque, masked, or
masked with a micromap). An instance of an opaque material traces a BLAS whose geometry is
marked `OPAQUE`, so a ray commits a hit on it with no candidate; a masked one traces the
unmarked BLAS as before. A mesh drawn both ways has a structure for each. Skinned characters'
refitted structures follow their material the same way, and terrain is always opaque. The shadow
ray at a traced hit (`ray_occluded`) stops at the first hit that counts
(`RAY_FLAG_TERMINATE_ON_FIRST_HIT`), since it only asks whether anything is there.

Both are the same answers sooner: the closest hit of an opaque triangle is the closest hit it
always was, and "is anything there" does not depend on which thing is found first. Eighteen
traced frames of `tests/ray_tracing.rs` and `tests/ddgi.rs` were byte-identical before and after,
and `tests/opacity_micromaps.rs` holds a scene of opaque and masked materials to it
(`ACKEE_RAY_OPAQUE_GEOMETRY=off` builds the old way, for that test).

### The bake (`ackee_geometry::micromap`)

Pure, deterministic and conservative — the micromap changes how fast a ray is answered, never
what the answer is:

- **The shader's texels.** The alpha is read at the level the traced alpha test samples,
  `RAY_ALPHA_MIP` (8, clamped to the texture's last level, as the shader's `textureSampleLevel`
  is), from the level the GPU holds: a cooked texture's own level, decoded as the GPU decodes it
  (BC7 is exactly specified), or the mip chain the renderer builds for a plain image, built the
  same way. The UVs are the set the base colour reads, without `KHR_texture_transform` — the
  traced alpha test ignores it too (a gap of the alpha test, recorded in the roadmap), and the
  micromap must agree with the alpha test, not the raster.
- **Conservative classification.** A bilinear sample is a convex combination of the four texels
  around it, so over a micro-triangle it stays within the range of the texels of the bilinear
  cells the micro-triangle touches. The micro-triangle's corners go to 16.16 fixed point in
  texel space, every cell its outline overlaps is found by a separating-axis test against the
  cell grown by 1/256 of a texel, and the range of their texels (with repeat addressing) is
  compared with the cutoff: **opaque** where the lowest texel times `base_color.a` passes by one
  eight-bit step (`EPSILON`), **transparent** where the highest fails by as much, **unknown**
  otherwise, leaning the way the centroid's sample does.
- **Subdivision by texel density.** A triangle's level is the smallest that leaves at most 10% of
  its micro-triangles unknown, up to `⌈½·log₂(4·texels)⌉` (micro-triangles of about a quarter
  of a texel at the baked level) and level 9. A triangle all one state takes a **special index**
  (fully transparent, opaque, unknown-transparent or unknown-opaque) and stores nothing;
  identical micromaps are stored once (`BTreeMap`, in first-use order); a primitive over its byte
  budget (4 MiB) is baked again a level coarser until it fits.
- **The layout.** Two bits a micro-triangle in **bird-curve order**, after the Vulkan
  specification's micromap indexing (`micro_triangle`, and its inverse); descriptors of 8 bytes
  (`offset`, `level`, `format`), the layout both `VkMicromapTriangleEXT` and
  `D3D12_RAYTRACING_OPACITY_MICROMAP_DESC` have.
- **Determinism.** Integer and `f64` arithmetic in a fixed order; triangles baked in chunks on the
  worker pool and joined in triangle order. One thread and many give the same bytes, and a golden
  hash holds the bake to what it was (`BAKE_VERSION` moves when it should change).

### Where micromaps come from

- **`ackee cook`** bakes a `<model>.omm` side-car for every model with a masked primitive that is
  neither skinned nor morphed (`CookKind::OpacityMicromap`), from the textures as they were just
  cooked, cached under the cook's cache directory by the hash of everything the bake reads.
- **A loose run** bakes at load, once a model (`game.rs`'s `model_micromaps`), and says so in the
  log; a side-car that does not match the model is baked again rather than used.
- The side-car (`ACKOMM`, `OMM_VERSION` 1) records, for each primitive, the **material key** (the
  base colour map's size and levels, UV set, cutoff, `base_color.a`, and the hash of the texels it
  read) and the **geometry key** (the hash of its triangles and UVs); decoding checks every count,
  offset and index.
- **At run time**, each frame the engine attaches the micromap of each masked mesh it has loaded
  (`attach_opacity_micromaps`) with the texture handle its material uploaded. The ray scene uses
  the micromap only for an instance whose material is still the one it was baked for — masked,
  the same cutoff, alpha and UV set, the same base colour texture, uploaded at the size and with
  the levels the bake read (a texture `texture_quality` or a device limit shrank samples another
  level and loses its micromap), not over the bindless limit — and only if the device builds the
  micromap's level. Anything else traces the masked BLAS.

### The builds

The micromap BLAS is a `wgpu::Blas` like every other, so the TLAS wgpu builds can name it, made
**large enough for the build with the micromap** (its index count doubled until wgpu-hal's own
size query for it reaches the size the driver asks for with the micromap), **built raw into its
handle**, and marked built (`mark_acceleration_structures_built`). The builds go in a raw encoder
of their own, spliced into the frame before the ray scene's other builds; they read buffers of
their own (the mesh's positions and triangles, copied when the micromap is attached, in the
arena's triangle order), not the geometry arena, so nothing of wgpu's state tracking for the
arena is assumed. A mesh's micromap is built once; its BLAS again whenever the arena moves.

- **Vulkan:** `VK_EXT_opacity_micromap` with its `micromap` feature, enabled where it was asked
  for through the device creation RTX Mega Geometry used, now shared (`vulkan_device.rs`, with
  the raw buffer helpers in `vulkan_raw.rs`); `vkCmdBuildMicromapsEXT`, then the BLAS with a
  `VkAccelerationStructureTrianglesOpacityMicromapEXT`. Ray queries read micromaps with no flag.
- **D3D12:** the BLAS's resource from the patched wgpu-hal (`AccelerationStructure::raw_resource`),
  the raw command list (28e), an opacity micromap array and `OMM_TRIANGLES` geometry, with the
  structures the `windows` crate lacks written out from DirectX-Headers. A D3D12 ray query honours
  micromaps only when declared `RayQuery<RAY_FLAG_NONE, RAYQUERY_FLAG_ALLOW_OPACITY_MICROMAPS>`,
  which the engine's vendored naga writes where the hal says the device has raytracing tier 1.2
  and compiles Shader Model 6.9 (`third_party/PATCHES.md`). So D3D12 needs DXC 1.9 and the Agility
  SDK 1.619 beside the game.

### Asked for, and a setting

Like RTX Mega Geometry, micromaps are **asked for** when the renderer is made
(`allow_opacity_micromaps`, `ACKEE_OPACITY_MICROMAPS=on|off`): on Vulkan the device is made with
an extension more, and a renderer that did not ask — a test, a screenshot, a parity run — is made
exactly as before. The windowed player asks. `RenderCaps::opacity_micromaps` says whether the
renderer builds them, `Renderer::why_no_opacity_micromaps` why not; the graphics setting
`opacity_micromaps` (on by default) turns their use off and on without rebuilding anything.
`RenderStats::opacity_micromaps` counts the meshes traced through one, the builds and the bytes.

## Consequences

- **The same answers.** On both backends the equivalence test traces 14,848 rays through forty
  leaf cards with and without micromaps and gets the same triangle at the same distance for every
  one, and the traced reflections and the probes' irradiance are identical (mean error 0, SSIM
  1.0, 0% apart) — the bounds the roadmap set were 1 level, 0.995 and 2%. With micromaps off, a
  renderer that may build them draws byte for byte what one that cannot draws.
- **What it saves** is the candidates' share of the traced passes, and it is bounded by what the
  alpha test's mip leaves decidable. On the foliage probe (7,680 leaf cards, traced reflections
  and probes at 1080p, [`docs/perf.md`](../perf.md) *Opacity micromaps over foliage*) a leaf atlas
  read whole takes the traced passes from 1.237 ms (809 fps) to 1.061 ms (943 fps) on Vulkan and
  from 1.145 ms (873 fps) to 0.808 ms (1,238 fps) on D3D12; the same atlas as games ship it, read
  at mip 8 (8×8 texels of a 2048 atlas, four fifths of a card undecided), saves nothing measurable
  on Vulkan and 4% on D3D12. Step 0 removes a few percent of the candidates and no measurable
  time there, since its opaque geometry is a floor and the trunks.
- **Vulkan and D3D12 agree** (amended 2026-10-12). The probe first measured NVIDIA's Vulkan
  driver handing the shader 29,081 candidates at full detail where D3D12 handed 3,758. That was
  not the traversal order: NVIDIA's Vulkan driver keeps compiled pipelines on disk, one cache
  per executable, keyed without the device's extensions, and handed the ray-query pipelines it
  had compiled for a device made without `VK_EXT_opacity_micromap` (the probe's first two
  renderers) to the device made with it, whose traversal then read all but a few
  micro-triangles as unknown. The hits stayed right, since the alpha test answers an unknown
  micro-triangle, so only the candidate counts showed it -- and the layout proof and the
  candidate test failed or passed by which test process had compiled the shaders first (driver
  617.14, RTX 4070). A device with micromaps now builds its shaders with `OPACITY_MICROMAPS`,
  which makes every ray-query shader a SPIR-V module of its own there (`common/ray_scene.wgsl`;
  `tests/shaders.rs` holds the modules apart, and `tests/opacity_micromaps.rs` traces with
  micromaps after a renderer without them, in one process). Both backends now hand the probe's
  shader 3,758 candidates at full detail and 48,558 at mip 8; the Vulkan timings in
  [`docs/perf.md`](../perf.md) were taken with the stale pipelines and are to be measured again.
- **Not covered:** skinned and morphing masked meshes (their structures are refitted from posed
  copies each frame), masked virtual geometry (its proxy and cluster BLAS), RTX Mega Geometry's
  clusters (whose build info has micromap fields this does not fill), and a mesh drawn with two
  different masked materials (the one it was baked for gets the micromap). All of these alpha
  test as before.
- **Memory:** a micromap is two bits a micro-triangle on the GPU, with its inputs and a copy of
  the mesh's positions and triangles kept beside it for rebuilding the BLAS.
- Building into a `wgpu::Blas` sized by doubling its index count over-allocates by up to twice
  what the build needs; a raw BLAS of exactly the size would need a raw TLAS too.

## Alternatives considered

- **Baking at a mip chosen by texel density (policy B).** It would decide far more of a leaf than
  mip 8 can, but the alpha test samples mip 8, and a micromap that decides differently from the
  alpha test changes what rays see; it waits for the traced alpha test itself to read a finer
  level, which is a change to the reflections' look to be made for its own sake.
- **Two-state micromaps** (`FORCE_OPACITY_MICROMAP_2_STATE`): no candidates at all, and
  approximate silhouettes. Not the reference, so not the default; nothing is stopping a game that
  wants them later.
- **A per-instance opaque flag** instead of step 0's keyed structures: wgpu's `TlasInstance` has
  no flags, and RTX Mega Geometry's raw TLAS would be the only place to set one.
- **Building the BLAS outside `wgpu::Blas`** in raw memory: the TLAS wgpu builds names its
  instances by `wgpu::Blas`, so that would mean the raw TLAS too, on both backends.
- **Reading the geometry arena** for the micromap BLAS, as wgpu's builds do: on D3D12 the arena's
  buffer is in whatever state wgpu last left it, which a raw list cannot know.
- **Baking on the GPU:** faster for huge models, and harder to make deterministic and testable
  than a CPU bake of a few milliseconds a model.
