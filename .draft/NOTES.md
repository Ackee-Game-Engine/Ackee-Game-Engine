# Phase 13g draft: screen-space reflections

Drafted in this worktree while 13f's local CI ran, on `phase-13g-ssr` off main. Nothing here is
compiled.

The roadmap's reflections item: "screen-space reflections on Full, falling back to reflection
probes, with specular occlusion from GTAO". This milestone does the screen-space part and falls
back to what already exists (the prefiltered environment). Reflection probes are 13h, and
improve the fallback without changing anything here.

## The problem this has to solve first

The renderer is **forward**, so there is no G-buffer to reflect from and nowhere to composite
reflections afterwards: by the time the scene is drawn, its specular is already in the pixels
and cannot be taken out again. Adding reflections on top would count the environment's specular
twice.

The way out is the ordinary one for a forward renderer: **march last frame's colour**. The
depth and motion pre-pass already runs before the forward pass, so this frame's depth is
available early; reflections are traced against it and sampled from the previous frame's HDR
target, reprojected with the motion vectors the pre-pass writes. The forward shader then reads
the result and blends it into its own specular term, in the one place that term is computed —
no double counting, no composite pass, and one frame of latency, which is what screen-space
reflections always have.

## What has to be added

1. **Normals in the pre-pass.** SSR needs a normal per pixel and the forward pass computes
   them too late. `motion.wgsl` gains a second colour target (`Rgba8Unorm`: octahedral normal
   in rg, roughness in b), written only when reflections are on, so the pre-pass costs nothing
   extra otherwise. Reconstructing normals from depth was the alternative and is visibly
   blocky on curved surfaces.
2. **A copy of last frame's HDR.** One `copy_texture_to_texture` after post-processing reads
   it (8 MB at 1080p, well under a tenth of a millisecond). When TAA is on its history is the
   same thing, but tying the two together would make reflections depend on the anti-aliasing
   setting, which is worse than the copy.
3. **`ssr.wgsl`**, at half resolution: per pixel, reconstruct the world position and normal,
   reflect the view direction, march the *depth buffer* in screen space (a fixed number of
   steps with a thickness test, then a binary refinement), and write the reprojected colour of
   the hit with a confidence: 0 where the ray left the screen, went behind geometry, or points
   back at the camera, faded near the screen edges so reflections don't cut off at them.
4. **`common/lighting.wgsl`** blends it into the specular the ambient paths compute:
   `specular = mix(environment_specular, ssr.rgb, ssr.a * fresnel_weight)`, where rougher
   surfaces take less of it (a mirror takes all, a matte surface none, and the march is not
   run at all above a roughness cut).
5. **GTAO specular occlusion**: the AO pass already computes GTAO on the Full tier, and the
   roadmap asks for the specular to be occluded by it. A cheap and standard form:
   `specular_occlusion = saturate(pow(n_dot_v + ao, roughness²) − 1 + ao)`, applied to the
   fallback specular, not to the traced one (a traced reflection already sees its occluders).

## Settings

`PostSettings` is the wrong home (this is not post-processing), so `ReflectionSettings
{ enabled, max_roughness, steps }` beside `VoxelSettings` and `ProbeSettings`, with
`environment: (reflections: true)` in a scene, next to `dynamic_gi`. Off by default, and the
Downlevel tier has none: it has no compute, no storage buffers and a tight pixel budget.

## Tests

`crates/ackee_render/tests/reflections.rs`:
- a mirror-flat floor under a bright red box reflects it: the pixels below the box are redder
  with reflections on, and identical to before with them off;
- a rough floor takes far less of it than a smooth one;
- geometry off the top of the screen doesn't reflect (the ray leaves and confidence goes to 0),
  and the image fades rather than cutting off at the edge;
- the Downlevel tier renders byte-identically with the setting on and off;
- determinism: two runs of the same frames agree (the march has no randomness, so this should
  be exact).

## Watch for

- The pre-pass only runs when something needs it (TAA or AO today). Reflections must ask for it
  too, or there is no depth to march.
- Half resolution means a full-resolution upsample; a depth-aware one, as the AO blur already
  does, or reflections bleed across edges.
- Transparent surfaces are not in the pre-pass, so they neither reflect nor are reflected. Say
  so in the ADR.
