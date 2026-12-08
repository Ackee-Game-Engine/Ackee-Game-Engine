# ADR 0017: Clustered forward shading

- **Status:** Accepted ([ADR 0069](0069-a-deferred-pipeline-beside-the-forward-one.md) adds a deferred pipeline beside it; forward stays the default)
- **Date:** 2026-09-14

## Context
Phase 7 adds point and spot lights, with a target of hundreds on screen in the lights sample and
1000 visible lights at 60 fps on the reference GPU. Phase 7e shaded them in a per-fragment loop
over every light in view, capped at 256. That doesn't scale, and it cost the same on every pixel
whatever the light count nearby.

Two families of techniques fit a forward renderer that also has to run on WebGL2:
1. **Deferred shading** with light volumes. It needs a G-buffer, which doesn't sit well with
   transparent, masked and unlit materials, MSAA, or WebGL2's limited render-target formats.
2. **Tiled or clustered forward shading.** Light lists per screen tile (tiled) or per view-frustum
   cell (clustered). Clustered avoids the depth discontinuities that make tiled lists long along
   silhouettes, and works for transparent surfaces too.

The renderer has two tiers (ADR 0015): Full has compute shaders and storage buffers, while
Downlevel (WebGL2) has neither.

## Decision
Clustered forward shading (`crates/ackee_render/src/clustered/`).
- **Grid:** 16 × 9 screen tiles × 24 depth slices, spaced exponentially between the camera's near
  and far planes (3456 clusters). A fragment finds its cluster from its pixel and its distance
  along the view direction.
- **Inputs, computed on the CPU for both tiers:**
  - `CullLight`s: each light's view-space position, range, direction and outer cone.
  - `BoundsInputs`: the view-space rays through the tile corners and the slice depths.
- **Full tier:**
  - The `cluster_bounds` compute pass turns the inputs into view-space boxes, only when the
    projection changes.
  - The `light_cull` compute pass tests every light against every cluster and writes
    `cluster_ranges` (offset and count) and `cluster_indices`.
  - Lights are a storage buffer. Budget: 4096 lights, 128 per cluster.
- **Downlevel tier:**
  - `cpu::bin_lights` does the same binning on the CPU.
  - Ranges and indices go to `Rg32Uint` and `R32Uint` textures read with `textureLoad`, and lights
    stay in a 16 KiB uniform.
  - Budget: 256 lights, 32 per cluster. *Update 2026-12-08: 170 lights (`DOWNLEVEL_LIGHTS`),
    since area lights made a light 96 bytes.*
- **Culling test:**
  - A sphere-vs-box test for every light.
  - Spot lights also get a cone-vs-bounding-sphere test (Bart Wronski's).
  - The WGSL mirrors `cpu.rs` operation for operation. The inputs are identical, so both paths
    produce the same lists.
- **Over budget:** when more lights reach the view than a tier's budget, the nearest to the
  camera are kept. Within a cluster, lists keep light order up to the capacity.
- **Render graph:** compute passes write buffers, which aren't textures, so the graph gained
  *declared* resources (`RenderGraph::declare`). They order passes, and a pass writing one is
  kept only if a kept pass reads it.
- **Scope:** only perspective cameras get point and spot lights. Directional lights stay in the
  frame uniform.

## Consequences
- **Good:** fragments loop over only the lights near them. The Full tier scales to thousands of
  lights, and the per-cluster cost is bounded on both tiers.
- **Good:** the two tiers share a single description of the grid and the culling. On a 1500-light
  scene, `tests/clustered.rs` finds the compute-built lists equal to the CPU-binned ones for all
  3456 clusters, and Full and Downlevel frames agree (SSIM ≥ 0.98).
- **Good:** scenes without point or spot lights skip clustering, and their frames are unchanged.
- **Cost:** CPU binning on Downlevel is O(clusters × lights), about 885k tests at the 256-light
  budget. The Full tier re-culls every frame even when nothing moved.
- **Cost:** exact agreement between CPU and GPU relies on the GPU not fusing multiply-adds in the
  cull shader. A mismatch would appear as a boundary cluster missing a light at its edge, where the
  light's range window is already near zero.
- **Later:** spot and point shadows (the shadow atlas) and GPU particles lit by clusters reuse the
  same lists. (*Update:* both landed later in Phase 7: spot and point shadow maps render in
  the `spot and point shadows` pass, and `lit_particles.wgsl` walks the same cluster lists.)
- **Later:** a deferred opaque path beside this one, on the Full tier, chosen per project, camera
  or player and walking the same cluster lists from a compute lighting pass:
  [ADR 0069](0069-a-deferred-pipeline-beside-the-forward-one.md) (Phase 72). Forward stays the
  default.
