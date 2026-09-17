# Phase 13h draft: reflection probes

Drafted in this worktree while 13g's local CI ran, on `phase-13h-reflection-probes` off main.
Nothing here is compiled.

13g gave smooth surfaces the screen's reflection and the sky's behind it. The sky is a poor
answer indoors: a mirror in a room reflects the room, and a screen-space ray that leaves the
frame should not fall back to a skybox the room cannot see. This is the fallback in between.

## Where the cube map comes from

The usual way to fill a reflection probe is to render the scene six times from its position.
That is a lot of machinery — six cameras, six passes, the whole forward pipeline reentered —
and it bakes: a captured probe shows the scene as it was when it was captured.

**Trace the voxel clipmap instead.** 13a-13c already put the scene around the camera into
voxels with the light in them, and 13b's `voxel_trace` marches it. A probe's cube map is then
6 × 32 × 32 rays — about 6,000, against the 65,000 the DDGI probes already trace each frame —
and it *follows the scene*, which is the point of this phase. The resolution is the voxels', not
the triangles', which for a rough fallback behind a screen-space trace is the right trade.

## The shape

- `ReflectionProbeDesc` in `ackee_scene::format`: an entity with `reflection_probe: Some((size:
  (x, y, z), blend: 1.0))` — a box of influence centred on the entity, and how far inside its
  edge the probe fades into whatever is behind it. Up to `MAX_REFLECTION_PROBES` (8) in a
  scene; more are ignored with a warning, as the light budget does.
- `ackee_render::reflection_probes`: one `CubeArray` texture, 32² a face with a full mip chain,
  one layer per probe, plus a uniform array of (centre, half extents, blend).
- A compute pass a frame traces **one face of one probe** (round robin), so a scene with eight
  probes refreshes every face within 48 frames and the cost is flat. A probe traced for the
  first time fills all six faces at once, or a scene would open with black mirrors.
- Prefiltering: the mip chain is the GGX prefilter `environment.rs` already builds for the sky.
  Reuse that code rather than writing a second one — extract it so both call it.

## Reading it

`ambient_specular` in `common/lighting.wgsl`, between the screen-space trace and the sky:

1. the probes whose box contains the shading point, smallest first (a small probe inside a big
   one wins: that is how level artists expect them to nest);
2. the reflection ray is **parallax-corrected** against that probe's box — the ray is
   intersected with the box and the cube map sampled toward the intersection, not toward
   infinity, or a mirror on a wall shows the room from the probe's position rather than its
   own;
3. the mip comes from the roughness, as the sky's does;
4. the probe fades out over `blend` metres inside its box's edge, into the next probe or the
   sky, so walking out of one doesn't pop.

The screen-space trace still wins where it has confidence. The chain is then: screen-space
reflection → reflection probe → sky → ambient hemisphere, which is the roadmap's item in full.

## Tests

`crates/ackee_render/tests/reflection_probes.rs`:
- a mirror in a red room reflects red, with no environment in the scene at all (the sky
  fallback would give it nothing);
- the probe's box bounds it: a mirror outside the box gets the sky, and one just inside gets a
  blend, not a jump;
- parallax: a mirror at one end of a long room reflects the near wall, not the far one — the
  test moves a coloured wall and checks which colour arrives;
- a scene with no probes renders byte-identically to before;
- two renderers agree, as ever.

## Watch for

- The cube array needs `TEXTURE_BINDING` as `CubeArray`, which the Downlevel tier cannot have
  (and does not need: it has no clipmap to trace). Gate the whole thing on the Full tier, and
  keep the binding out of the Downlevel frame layout, as the probes and reflections already
  are.
- Cube faces are traced in world space from the probe's centre; the clipmap only covers the
  camera's surroundings, so a probe far from the camera traces nothing. Fade its contribution
  in by how much of the cascade it sits in, and say so in the ADR rather than letting mirrors
  go black when the camera walks away.
- Six faces at 32² with a mip chain is 8 probes × 6 × ~1.4k texels × 8 bytes ≈ 0.5 MB. Cheap.
