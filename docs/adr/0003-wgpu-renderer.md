# ADR 0003: wgpu as the rendering backend

- **Status:** Accepted (the render graph described below was built later; see [ADR 0015](0015-render-graph-and-tiers.md))
- **Date:** 2026-09-12

## Context
The first targets are Windows and Linux, and macOS and Web are possible later. Writing separate DX12 and Vulkan backends by hand would take a large share of the early roadmap.

## Decision
Build `ackee_render` on **wgpu**, with **WGSL** shaders validated and translated by naga. The renderer starts as a forward pipeline (Phase 1) and grows into a render graph with PBR, shadow maps and post-processing (Phase 3).

## Consequences
- **Good:** one backend covers DX12 and Vulkan now, and Metal and WebGPU later. The API is safe Rust with good validation errors.
- **Cost:** we depend on wgpu's feature set and release schedule. Cutting-edge features (ray tracing, mesh shaders) may arrive later than with native APIs. If needed, a backend-specific path can be added behind the render graph.
