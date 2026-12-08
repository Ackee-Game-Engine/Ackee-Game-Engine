# ADR 0069: A deferred pipeline beside the forward one

- **Status:** Accepted (Phase 72; specified as Phase 23's D1–D8)
- **Date:** 2026-10-26

## Context

The renderer is clustered forward ([ADR 0017](0017-clustered-forward-shading.md)) on two tiers
([ADR 0015](0015-render-graph-and-tiers.md)). Every opaque surface is shaded once, in
`shade_lit` (`common/forward_shading.wgsl`), which resolves the material, the decals, the
weather, every light, the ambient chain, the haze and the fog per fragment. Its pre-pass already
leaves it almost no overdraw, so forward is not losing to deferred on shading each pixel once.
What it loses on is:

- **quad overshading**: a meshlet or virtual-geometry triangle a pixel or two across still runs
  the whole lit material shader for four lanes;
- **a long, branchy material shader** carrying the lighting loop, which holds registers across
  every light of every material;
- **the depth twice**: the forward pass draws a depth of its own unless `depth_reuse` is on;
- **decals and weather invisible to reflections**: SSR and the traced reflections read the
  pre-pass's normal, which never saw a decal, a puddle or snow;
- **guide buffers** for Ray Reconstruction that virtual geometry, terrain and foliage hand
  neutral grey.

Unreal's renderer is deferred by default, and the phases after this one lean on a G-buffer
(material graphs, Phase 74; light functions; near-field GI). This ADR records the second, deferred
opaque path: what it shares with forward, what it reproduces, what it leaves forward, the
G-buffer's layout and the shading models.

## Decision

### The choice

`RenderPipeline::{Forward, Deferred}`, chosen in this order, the first that says wins:

1. the `render_pipeline` graphics setting (0 forward, 1 deferred, NaN hands it back), by name
   through ABI 1.11's path, so no ABI change;
2. the active camera's `Camera::pipeline` (written to the scene only when set);
3. the project's `[render] pipeline = "forward" | "deferred"` in `ackee.toml`, copied into
   `game.toml`; `ACKEE_RENDER_PIPELINE` overrides it for a run (what `ackee parity --pipeline`
   sets);
4. forward.

The main thread resolves it into the frame settings, so it travels in the packet. Read-only
beside it: `render_pipeline_active` (what the last frame drew) and
`render_pipeline_available_deferred` (the Full tier). Asking for deferred on Downlevel draws
forward and says so once in the log. Two pipelines do not blend, so it is not a volume setting.

A deferred frame also falls back to forward, for that frame only and with the reason in
`render.stats`, where the forward path's own depth reuse would not hold: hair or virtual
geometry writing the depth first, a morphing draw on the vertex path, a debug view (the debug
views draw forward in either mode, except the G-buffer's own), an orthographic camera, or a
render size other than the pre-pass's.

### The pass-by-pass table

| Pass | Deferred |
|---|---|
| sky blend, skinning, cloth, meshlet cull, hair simulation and expansion | shared, unchanged |
| virtual raster / software / merge / resolve | shared; a frame that draws virtual geometry draws forward (the resolve shades into the HDR target itself; its G-buffer variant is left) |
| light cull | shared: the lighting pass walks the same `cluster_ranges` and `cluster_indices` |
| shadow cascades, spot and point shadows, rain occlusion, coloured shadows, cloud shadow | shared, unchanged |
| acceleration structures, voxelize, probe update, reflection probes, volumetric fog, atmosphere, clouds | shared, unchanged |
| depth and motion pre-pass (and its recovery) | shared and always drawn in deferred; its depth is the frame's |
| ray-traced reflections, SSR | reproduced: in deferred they run after the surface pass and a `g-buffer normals` pass that writes GB1 into the pre-pass's normal target |
| ambient occlusion, contact shadows | shared; read the depth |
| **G-buffer** | deferred only: equal depth test over the pre-pass, no depth write |
| **surface (decals then weather)** | deferred only, compute, in place on the G-buffer |
| **lighting** | deferred only, compute, 8×8 tiles, writes the HDR target |
| forward pass | reproduced: the opaque draws with no G-buffer entry point and the non-deferrable materials (equal test, no depth write), then the sky, then everything that blends, unchanged |
| outlines, forward pass over the ink | shared, unchanged |
| sky events, water, fog beams, precipitation, hair cards and strands, lens flares | shared, unchanged (they read the pre-pass depth, which is the frame's) |
| reactive mask, TAA, upscalers, frame generation, subsurface blur, camera effects, post, UI | shared, unchanged: the lighting pass leaves the HDR target and the pre-pass's scatter albedo exactly as forward's opaque pass does |
| debug views | forward, except the G-buffer's own views (72e) |

### The G-buffer

Five `R32Uint` targets and an emissive one, 24 bytes a pixel, at the render size. `R32Uint`
because it is the format every WebGPU device can read and write in place from compute, which the
surface pass needs.

| Target | Bits |
|---|---|
| GB0 | base colour, sRGB-encoded 8:8:8 (bits 0–23); material occlusion 8 (24–31) |
| GB1 | shading normal, octahedral 12:12 (0–23); roughness 8 (24–31), before specular anti-aliasing |
| GB2 | geometry normal, octahedral 10:10 (0–19); p2 6 (20–25); the specular anti-aliasing kernel 6 (26–31) |
| GB3 | metallic 8 (0–7); specular 8, the dielectric F0 over 0.16 (8–15); p0 8 (16–23); p1 8 (24–31) |
| GB4 | shading model 4 (0–3); flags 4 (4–7: view model, weathered, back face, spare); snow cover 8 (8–15); material slot 16 (16–31) |
| E | emissive, `Rg11b10Ufloat`, already times the material's emissive strength |

The plan stored the roughness after specular anti-aliasing. As built it stores the roughness as
the material has it and the filter's kernel beside it, and the lighting pass widens the direct
light's roughness by the kernel while the ambient takes it as it is, which is what forward does:
with the filtered roughness in the ambient as well, a small, smooth-shaded cylinder showed its
facets in the reflections (the kernel is constant across a triangle), and the warehouse's pipes
came out at SSIM 0.91 against forward. The geometry normal gives up two bits a side for it.

Motion vectors stay the pre-pass's `Rg16Float`; the diffusion-profile code and the scatter albedo
stay in the pre-pass targets the subsurface blur already reads, and the lighting pass reads the
scatter albedo from there to make forward's scatter split. 49.8 MB at 1080p, 88.5 MB at 1440p,
199 MB at native 4K.

The **material slot** is the material's pool index, written into `MaterialUniform::maps.z`
(which nothing else reads). Each deferred frame copies the uniforms of the materials its G-buffer
pass drew into a storage table indexed by slot, and the lighting pass makes the slot's entry its
`material` before it shades, so every `material_*` function the forward shader calls answers
the same in compute.

### Shading models

| ID | Model | p0 | p1 | p2 |
|---|---|---|---|---|
| 0 | none (no deferred surface: background, or drawn forward) | | | |
| 1 | Standard (the glTF layers by slot) | clearcoat | clearcoat roughness | translucency transmittance |
| 2 | Toon (a Standard surface in a toon scene that did not opt out) | facet lean | rim curvature | translucency transmittance |
| 3 | Skin | specular occlusion | | translucency transmittance |
| 4 | Eye (the sclera, iris and cornea; teeth are Standard with scatter) | | scatter weight | translucency transmittance |
| 5 | Unlit | | | |

Sixteen fit in four bits; a new kind earns one. Toon's two screen-derivative terms are computed
where `dpdx` exists, in the G-buffer pass: the normal's lean against its facet into p0 and the
rim's curvature into p1; every other toon value is scene-wide and already in the frame uniform.
Skin resolves its regions, pores and wrinkles in the G-buffer pass and folds its cavity into the
specular; the eye resolves its refraction, pupil, caustic, veins and cornea into the base colour
and roughness. The translucency term stores `exp(-4 · thickness)`, the transmittance the forward
term computes from it.

### What stays forward

- Everything that blends: the Transparent template, sprites, particles, trails, glass, water,
  the fog beams, precipitation, hair cards and strands, the eye's tearline and occlusion shells.
- Materials marked **non-deferrable** by the loader, each with its reason: anisotropy (it needs
  the tangent frame), transmission and volume (glass reads the scene behind it), a sheen map,
  iridescence (its film reads a map). They are drawn by the forward shader after the lighting,
  with an equal depth test, and listed in `render.stats` and the Problems panel.
- The opaque paths that have no G-buffer entry point yet (terrain, foliage, vertex animation,
  impostors, the meshlet paths): drawn forward after the lighting in the same way, so a deferred
  frame is always whole.
- The whole Downlevel tier.

### Tiers, MSAA and the graph

Full tier only: the surface and lighting passes are compute and the tier's sixteen sampled
textures are spent. No MSAA in either pipeline. The two pipelines are one sequence of passes with
a branch where the opaque scene is drawn, not graph variants; the G-buffer targets are the graph
pool's transients, so a forward frame allocates none. VRS (ADR 0067), where it lands, takes the
per-draw rates only on the G-buffer pass.

## Consequences

- **Good:** forward is untouched: every deferred shader is a separate build of the same sources
  with `DEFERRED` defined, and the forward pipelines never see that define.
- **Good:** decals cost only the pixels in their clusters, and no material shader walks them.
- **Good:** a material, a path or a frame the deferred pipeline cannot take is drawn forward, so
  switching never loses a surface.
- **Cost:** 24 bytes a pixel of targets and the traffic to write and read them (about 70 bytes a
  pixel all told: 145 MB a frame at 1080p, 580 MB at 4K).
- **Cost:** the lighting pass reconstructs the world position from the depth, reads quantized
  normals and colours, and the appearance override's tint goes on before the weather rather
  than after it, so deferred matches forward within a tolerance (SSIM ≥ 0.98, a mean difference
  of at most 2/255), not byte for byte.
- **Later:** SSR and the traced reflections reading GB1 (D5), Ray Reconstruction's guides from
  the G-buffer, G-buffer entry points for terrain, foliage, the meshlet paths and the
  virtual-geometry resolve; the measured results are in `docs/perf.md` and Phase 72's notes.

## As built (2026-10-26)

- **A deferred frame is the depth-reuse frame.** The G-buffer pass and the forward pass inside
  deferred draw over the pre-pass's depth with the depth-reuse pipelines' test, less-or-equal
  rather than equal, because the pre-pass and the G-buffer pass place their vertices with
  different shaders. So a deferred frame inherits depth reuse's one change to the picture: a
  single-sided surface seen from behind, which the pre-pass drew, is drawn rather than seen
  through. The warehouse's open pipe ends make that the one parity row outside the tolerance
  (SSIM 0.908); a deferred-only pre-pass that culls single-sided back faces is the fix left open.
- **Built:** the choice, the G-buffer on the vertex and both meshlet paths, the surface pass, the
  lighting pass, the forward pass inside deferred, the reflections reading GB1 (a `g-buffer
  normals` pass writes it into the pre-pass's normal target, and the traced and screen-space
  reflections run after it; the outlines then read it too), one surface function for both
  pipelines (`material_surface`, 72b), the G-buffer views and the `render.pipeline` and
  `render.debug_view` MCP tools. **Left:** the passes as functions, G-buffer entry points for
  terrain, foliage, crowds, impostors and the virtual-geometry resolve, Ray Reconstruction's
  guides from the G-buffer, tile classification (not needed so far), light functions and
  lighting channels (72c) and near-field GI (72d).
- **Also falls back to forward:** a frame with Ray Reconstruction on, whose guides split the
  pre-pass (`DeferredFallback::RayReconstruction`).
- **Measured** (`docs/perf.md`): on the night-city stand-in the G-buffer, surface and lighting
  passes cost 0.13-0.27× of forward's forward pass, and the same as a forward pass that reuses
  the pre-pass's depth; the villa at 4K is 13% faster deferred.
