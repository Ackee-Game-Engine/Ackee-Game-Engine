# ADR 0018: Baked GI and IBL

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Until Phase 7, ambient light was a hemisphere term from the main directional light: the same
everywhere, never occluded, and with no bounced color. Phase 7 asks for image-based lighting
from a sky and baked global illumination that works on both render tiers (ADR 0015), including
WebGL2, which has no compute shaders or storage buffers. Phase 13 plans DDGI, and it will need a
ground truth to compare against.

The options were:
1. **Lightmaps.** They need a second UV set for every mesh, a UV packer, and per-object
   textures. Dynamic objects still need probes.
2. **Runtime GI** (DDGI, SSGI, voxel cone tracing). This needs compute, or is noisy, or is
   screen-space only. None of it fits WebGL2.
3. **Probe volumes baked offline**, interpolated per fragment. Static and dynamic objects light
   the same way, and the data is a few small textures.

## Decision
Cook the image-based lighting, bake light probe volumes with a CPU path tracer, and fall back
from the probes to IBL to the hemisphere term.

- **IBL** (`ackee_asset::environment`, Phase 7h):
  - An equirectangular `.hdr` becomes a skybox cube, a GGX-prefiltered specular cube (5 mips)
    and L2 spherical-harmonic irradiance.
  - The split-sum BRDF table is computed once per process.
  - Cooking stores these as `ACKENVMP`; loose files are filtered when they load.
- **Probe volumes:**
  - A `light_probes` component describes an axis-aligned box around its entity, with a spacing
    (at most 64 probes per axis), samples, bounces and a file.
  - Each probe stores **L1 SH** irradiance / π (4 RGB coefficients), the **mean distance** to
    the surrounding geometry, and a **validity** flag (0 when more than a quarter of its rays
    hit back faces, i.e. it sits inside geometry).
  - The file is `ACKPROBE`.
- **Baker** (`crates/ackee_bake`):
  - A binned-SAH BVH over the scene's triangles.
  - Materials use base color and emissive factors, not textures. Transparent materials don't
    block light.
  - Lights use the renderer's formulas and units. The sky is the environment (a blurred mip) or
    the hemisphere term.
  - Each probe traces uniform-sphere paths with next-event estimation and cosine-weighted
    bounces.
  - Probes run in parallel with rayon. Each seeds a SplitMix64 generator from the bake seed and
    its index, so the result doesn't depend on the thread count.
  - `ackee bake` bakes the startup scene. The editor's Project > Bake Lighting bakes the
    unsaved document on a background thread and reloads the probes.
- **Shading on both tiers:**
  - The volume is one `Rgba16Float` 3D texture with four texels per probe along Z, read with
    `textureLoad`. WebGL2 has 3D textures, and its 256-texel depth limit fits 64 probes × 4.
  - The shader blends the 8 corner probes by hand: trilinear weight × a wrap term toward the
    normal × a distance term (mean² / distance², for probes probably behind geometry) ×
    validity.
  - Coverage fades to zero half a cell outside the volume, where shading returns to the
    environment or the hemisphere.
  - Specular stays from the environment or the hemisphere, dimmed by the ratio of probe to sky
    irradiance.
  - One volume is active at a time.

## Consequences
- **Good:** one data path for WebGL2 and WebGPU. Full and Downlevel frames match within 2
  levels in the tests.
- **Good:** bakes are deterministic, so baked files can be compared in tests and diffs. The same
  tracer can serve as the reference for Phase 13's DDGI.
- **Good:** scenes without a sky or probes render exactly as before.
- **Cost:**
  - L1 SH is smooth; small bright details and sharp occlusion edges blur over a cell.
  - The isotropic mean distance is a weak visibility test next to thin walls, so volumes should
    keep probes out of walls (invalid probes are ignored) or use a finer spacing.
- **Cost:** a baked volume is only right for the scene it was baked from. Moving geometry or
  lights needs a re-bake, and the renderer doesn't warn about stale bakes.
- **Later:**
  - Several volumes with blending.
  - Texture-averaged albedo in the baker.
  - Directional (octahedral) visibility, which DDGI needs anyway.

## Corrected in Phase 13
The path tracer's own bounces did not keep the "irradiance / π" convention above. A surface's
outgoing radiance was `albedo * irradiance` where a Lambertian surface sends back
`albedo * irradiance / π` — the same `albedo / PI` the forward shader uses — so every bake since
this ADR had bounce light π times too bright, while the sky and emissive paths were right.
Phase 13's convergence test (`crates/ackee_engine/tests/gi.rs`), which compares the tracer with
the renderer's own probes, is what turned it up. Fixed in `tracer::trace_path`, with an analytic
test beside the sky one: a white floor under a sun of radiance 1 leaves at 1/π, which is what
the shader would draw on it. Baked volumes from before that need re-baking; the two in
`samples/` were.

## Extended in Phase 21
"Several volumes with blending" is half done, along the axis a day needs it: a volume with
`light_probes.times: [hours]` is baked once per hour of the day, with the sun and moon where
the clock puts them (`ackee_bake::bake_scene_at`), into one file per keyframe
(`lighting/yard.06.00.probes`). `ackee_engine::probe_keyframes` loads the day and picks the two
keyframes the time of day falls between, with the weight along the segment.

*Update 2026-12-08: the blend below was built in the same phase. `Renderer::set_light_probes_blend`
mixes the two keyframes on the CPU into the one texture
([ADR 0046](0046-precipitation-surface-state-and-clouds.md)); volumes overlapping in space are
still open.*

What is still open is the blend itself: the GPU holds one probe texture, so the runtime uploads
the *nearer* keyframe and cuts at each midpoint. The pair and the weight already exist at
`ProbeKeyframes::current`, and `probe_keyframes::push_to_renderer` is the one function that
changes when `Renderer` grows `set_light_probes_blend(a, b, t)`. Several volumes *in space* —
two boxes overlapping, blended by where the camera is — is untouched and still later work.
