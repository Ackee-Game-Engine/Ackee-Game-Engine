# ADR 0031: Screen-space reflections

- **Status:** Accepted (on GPUs with ray queries [ADR 0033](0033-ray-scene.md)'s traced reflections come first and this trace fills what they skip; [ADR 0153](0153-six-things-a-game-asked-for.md) adds planar reflections)
- **Date:** 2026-09-16

## Context
Phase 13's reflections item: screen-space reflections on the Full tier, falling back to what
was already there, with specular occlusion from the ambient occlusion pass.

The renderer is **forward**. That decides most of this:

- there is no G-buffer to reflect from — no per-pixel normal, roughness or albedo after the
  scene is drawn;
- there is nowhere to composite reflections afterwards either. By the time the scene is in the
  HDR target its specular is already in the pixels, and adding reflections on top would count
  the environment's specular twice.

The options were:
1. **A composite pass after the forward pass**, adding reflections on top. Simple, and wrong:
   every mirror surface gets both the environment's reflection and the traced one.
2. **A G-buffer** for reflections alone. That is a deferred renderer's answer, and a large
   change to pay for one effect.
3. **Trace before the forward pass, against the previous frame's colour.** The depth and motion
   pre-pass already runs first, so this frame's depth is there to march; the colour to sample is
   the one the previous frame finished with, reprojected with the motion vectors the pre-pass
   writes. The forward shader then reads the result in the one place its specular is computed.

## Decision
Option 3 (`crates/ackee_render/src/screen_space.rs`, `shaders/ssr.wgsl`).

### The pass
- Half resolution, after the depth and motion pre-pass and before the forward pass.
- A pixel reconstructs its view-space position and normal **from depth** — the same
  reconstruction `ao.wgsl` uses, since there is no normal buffer. A pre-pass that wrote one
  would cost every frame that uses the depth for anything else.
- It reflects the view direction, marches the depth buffer in view space with a thickness test,
  then halves the last step five times so the hit lands on the surface rather than wherever the
  march happened to stop.
- On a hit it reads the previous frame's colour at that pixel, moved back by this frame's
  motion vector. It writes that colour and a confidence: 0 where the ray left the screen, found
  nothing, or points back at the camera (where screen-space reflections look worst), fading
  toward the screen's edges so reflections don't cut off at them.
- The lit frame is copied for the next frame after anti-aliasing and before post-processing:
  reflections want the scene's own light, not a tonemapped image.

### Reading it
`ambient_specular` in `common/lighting.wgsl` — the one place every ambient path now computes
its specular — blends the traced colour over the environment's:

- **roughness decides how much.** The trace is a mirror ray, so a surface takes less of it as
  it roughens and none past `max_roughness`. Blurring the trace for rough surfaces is not
  something this does, and pretending otherwise would look worse than the environment map.
- where the confidence is 0, the environment's reflection is all that is left. That fallback is
  the whole reason this is safe: a screen-space trace can always fail, and something has to be
  behind it.
- **Specular occlusion from GTAO**: the fallback is dimmed by
  `saturate(pow(n·v + ao, roughness²) − 1 + ao)`, so a crease that hides most of the sky hides
  most of its reflection too. Only the fallback — a traced reflection has already seen whatever
  was in the way.

### Settings
`PostSettings::reflections`, beside `ambient_occlusion` (which is a screen-space effect living
there too), and `environment: (reflections: true)` in a scene. Off by default. The Downlevel
tier never traces: it has no pre-pass budget to spare and its frame layout has no binding for
the result.

## Reflection probes
The fallback behind the screen-space trace is not the sky for long. A probe is a box in the
scene with a cube map at its centre, and where one covers a surface it stands in for the sky:
indoors the sky is simply the wrong answer, and a ray that leaves the frame should not fall
back to a skybox the room cannot see.

- **The cube map is traced, not captured.** The usual way to fill a probe is to render the
  scene six times from where it stands — six cameras, six passes, the forward pipeline
  reentered, and a result that is only as fresh as its capture. The voxel clipmap is already
  the scene around the camera with the light in it, and `voxel_trace` marches it, so a face is
  64 × 64 rays (about 25,000 for a whole probe, against the 65,000 the DDGI probes already
  trace each frame) and it *follows the scene*. The resolution is the voxels', not the
  triangles'; behind a screen-space trace that is the right trade.
- One face of one probe is retraced a frame, round robin, so the cost is flat however many
  probes a scene has. A probe traces all six the first time it appears, or a scene would open
  with black mirrors.
- **The mips are a GGX prefilter, as the sky's cube map's are**, run on the GPU: five of them,
  64² down to 4² a face, for roughness 0 to 1 in even steps. The rays land in a second cube
  that is box filtered down to one texel and never shaded from; each texel of a prefiltered
  mip gathers 64 to 256 importance samples out of it *by direction*, each at the mip as wide
  as its share of the lobe. A retraced face refilters its whole probe, since a rough lobe on
  any face reaches into it (about 700,000 texture samples, all told).

  This was first a 2 × 2 box filter of each face on its own, down to a single texel, on the
  reasoning that nobody would notice behind a screen-space trace. With reflections off, in a
  dark room with a few bright panels, everybody did: a wall of roughness 0.6 read 4 × 4
  faces that knew nothing of each other, a panel was one texel at full strength beside
  texels at none, and the room came out in hard blocks of light with seams between them. The
  last mip stops at 4² for the same reason: six texels can only be blended three at a time.
- **Parallax:** the reflection ray is intersected with the probe's box and the cube map is read
  toward that point, not toward infinity — otherwise a mirror on a wall shows the room from the
  probe's position rather than its own. The distance to the box's side is taken per axis with
  the ray's sign out of both the distance and the speed; the first version left it in the
  distance alone, a ray heading down any axis went *backwards* through the surface, and a wall
  came out in four differently lit quadrants around the point facing the camera. A test now
  looks down a shaft of four coloured walls at a mirror and wants each side of the frame to
  show its own.
- A probe has faded to nothing at its box's edge, so **a box drawn along a room's walls shows
  on none of them**: make it the room and a little of the walls, and keep `blend` under the
  margin.
- The smallest box containing a surface wins, so a probe inside another nests the way a level
  expects; a probe fades out over the last `blend` metres inside its box, and where its own
  rays met nothing (the face's alpha) the sky shows through instead of a hole.
- `reflection_probe: Some((size: (10, 6, 10), blend: 1.0))` on an entity. It needs the scene's
  `dynamic_gi` on, since the cube map is traced from the clipmap that setting builds.

## Consequences
- **One frame of latency**, which is what screen-space reflections always have, and a copy of
  the HDR target (16 MB at 1080p) each frame they are on.
- Asking for reflections asks for the depth pre-pass, as ambient occlusion and TAA already do.
- **Transparent surfaces neither reflect nor are reflected**: they are not in the pre-pass, and
  they are drawn after the trace.
- Reflections are traced at half resolution and read with a bilinear sample, so a reflection of
  a thin object softens. The alternative is full resolution at four times the cost, which the
  phase's 3 ms budget does not have room for beside the probes.
- Behind the trace is a reflection probe where one covers the surface (above), and the
  prefiltered environment elsewhere.
