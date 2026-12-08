# ADR 0086: Cheaper shadows are measured on the reference machine first; the path-traced reference view is built

- **Status:** Proposed (Phase 48). The path-traced reference view (48b) is built. Which shadow technique to build (48a) is undecided: the villa's cascades were measured on 2026-10-11, and the Veilwood and the two candidates are not yet.
- **Date:** 2026-10-09

## Context

The Veilwood's cascades cost 9–30 ms (Phase 33d), and 33d showed the cost is not in vertex
fetch. Phase 48a asks for three ways of shadowing the sun to be measured against each other on
the Veilwood and the villa, before anything is built:

- the cascades as built;
- ray-traced sun shadows from the ray scene, where the device has ray queries;
- virtual shadow maps that cache pages and redraw only the pages that a moving object or the
  sun invalidates.

The comparison covers time, memory and image differences. The measurements in `docs/perf.md`
are all from the reference machine: an RTX 4070 with a Ryzen 5 7600, on Windows 11 and Vulkan.

## Decision

### 48a waits for the reference machine

The phase was built in a cloud container whose only GPU is llvmpipe. llvmpipe's timings say
nothing about a hardware GPU's, and it has no ray queries, so none of the three can be measured
there. Building the two candidates first and measuring them later would reverse the order 33d
established, which this phase repeats: measure, then build only what wins. So:

- The method is written in `docs/perf.md` (*Cheaper shadows: what to measure*): the views, the
  runs, and what each candidate needs as a prototype.
- No candidate is built yet. The cascades stay as they are, on both tiers.
- This ADR stays Proposed until the numbers are in. It then records the decision: ray-traced
  shadows on the Full tier with ray queries, virtual shadow maps, or neither.

### 48b, the path-traced reference view, is built on the baker

The baker already has a path tracer on the CPU and on the GPU (`ackee_bake`), with the
renderer's light units, its diffuse model and its sky. The reference view uses it from a
camera instead of from a probe:

- `ackee_bake::reference::render` is the CPU's image.
- `GpuBaker::reference_view` accumulates the same image a sample per pixel per call, through a
  `view_pass` entry point added to the bake shader. It reuses the shader's traversal, materials,
  lights and sky.
- The two converge to the same image rather than tracing the same paths. The probes need
  path-for-path agreement; a reference image does not.

The editor's **Show ▸ Path Traced Reference** runs it at a quarter of the viewport, a sample per
frame, and restarts whenever the camera or the scene changes. It is exposed as the viewport is
(added 2026-10-10; it was fixed at 1.0): the scene's multiplier, the physical camera's
settings, or the meter's settled value computed from the traced image itself, blended with the
render volumes around the camera. Exposure is applied after accumulation, so a change of
exposure alone re-exposes the samples rather than restarting.

48b was built before 48a's measurements because it does not depend on them: it is a debug view,
and the shadow techniques 48a compares are judged against the renderer's own images. It traces what the baker sees:
geometry, base colours, emission, lights and sky. That is the diffuse lighting the probes,
shadows and ambient terms should reproduce, not the specular. `ACKEE_BAKE_SOFTWARE=1` lets the
GPU baker use a software adapter, so its shaders can be checked on a machine with no GPU.

## Consequences

- Phase 48 is not done until 48a's measurements and its decision are in this ADR.
- The bake shader gains a second bind group used only by the view. The bake passes do not
  reference it, so their layouts and results are unchanged.
