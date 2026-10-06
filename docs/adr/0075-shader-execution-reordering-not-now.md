# ADR 0075: Shader execution reordering, not now

- **Status:** Accepted (Phase 28j: the decision is to not build it yet)
- **Date:** 2026-10-03

## Context
Shader execution reordering (SER) lets a ray-tracing shader sort its threads by what they hit
before shading them, so that threads running the same material run together. NVIDIA exposes it
on Vulkan as `VK_EXT_ray_tracing_invocation_reorder` (formerly NV), and D3D12 as DXR 1.2's
`MaybeReorderThread` with hit objects in Shader Model 6.9. The RTX 4070 this engine is measured
on reports both (Phase 28's audit, raytracing tier 1.2).

Phase 28j was planned as "SER, if the engine grows ray-tracing pipelines": prototype it on
Vulkan against the inline path and record the decision either way. Looking at what it would
take, before writing the prototype:

- **SER needs ray-tracing pipelines.** Reordering happens in a raygen shader. Every traced pass
  in Ackee — the reflections (ADR 0033), DDGI's probe rays, the traced shadows — uses inline ray
  queries from compute and fragment shaders, which SER does not touch.
- **wgpu 30 has no ray-tracing pipelines.** `wgpu-types` has the feature flag, the vendored
  wgpu-hal's Vulkan backend has `create_ray_tracing_pipeline` and `trace_rays`, its D3D12
  backend has `unreachable!()` there, and `wgpu-core` and `wgpu` expose nothing. (The roadmap's
  earlier "wgpu has ray-tracing pipelines on Vulkan" was wrong: only hal has them.)
- **naga has no hit objects.** naga 30 knows the ray-tracing stages but not
  `HitObject`/`hitObjectNV`, so the raygen shaders would be a second shader source — HLSL
  compiled by DXC, or GLSL to SPIR-V — beside the WGSL every other pass is written in.
- So SER means: raw ray-tracing pipelines and descriptor sets on Vulkan through hal, a raw DXR
  pipeline and root signature on D3D12 through the raw command list (28e), shader binding
  tables, and every traced pass written twice.
- **What it would buy is small for what is traced today.** The reflections trace one GGX ray per
  pixel at half resolution, mostly coherent, into one uniform material model (the ray scene's
  bindless table); probe rays are few and shade cheaply. SER's published wins are for divergent
  secondary bounces over many materials — path tracing.

## Decision
SER is not built now. The traced passes stay on inline ray queries in WGSL on both backends.

Reopen when **any** of these holds:

1. A path-traced mode (divergent multi-bounce rays) is scheduled on the roadmap.
2. wgpu exposes ray-tracing pipelines on both Vulkan and D3D12 and naga has hit objects — or
   the owner accepts raw pipelines and a second shader source for the traced passes.
3. On a shipped preset, a traced pass costs at least 3 ms and at least half of it is hit
   shading rather than traversal (measured on the Veilwood or the storm).

If reopened, the first step is a Vulkan-only `examples/ser_probe.rs` (about a week): the
reflection pass as a raygen shader with and without `reorderThread`, against today's inline
pass. Go ahead only if SER saves at least 25% of a path-traced pass and at least 10% of a
shipped traced pass.

A cheaper measurement can come first, without SER: split the reflection pass into trace-only
and trace-and-shade on the Veilwood (one or two days) to see how much of its time hit shading
is at all.

## Consequences
- No raw ray-tracing pipelines, shader binding tables or second shader source enter the
  renderer; the vendored wgpu-hal carries no ray-tracing pipeline changes.
- Opacity micromaps (28h) are the Phase 28 ray-tracing work that does help today's passes,
  because inline ray queries honour them.
- Phase 28's milestone does not wait on SER: 28j is closed by this record.
