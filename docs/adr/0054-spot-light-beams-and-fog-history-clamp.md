# ADR 0054: Spot light shafts drawn per pixel, and the fog's history clamped

- **Status:** Accepted; the cap of eight beams superseded by [ADR 0061](0061-a-shaft-for-every-spot-light.md)
- **Date:** 2026-09-28

## Context
Two faults in the volumetric fog, both reported from Fogbound's Lighthouse Point, where a
4.5-degree, 110-million-candela spot light turns once every sixteen seconds through a haze box
around the lantern:

- **The beam was a row of squares.** The fog is a 160 x 90 x 64 froxel grid (ADR 0040), so a
  froxel is ten pixels across at 1600 x 900. A narrow cone's shaft is thousands of times brighter
  than the air beside it; the shading reads the volume with a trilinear filter, so its edge is a
  ramp between froxel centres, and after the tone curve has flattened the top of that ramp what
  is left of the edge is a staircase of ten-pixel steps. From the pier the shaft read as a string
  of blobs, and the steps crawled as it turned. The cluster grid was not the cause here --
  Fogbound's camera reaches 500 m and the froxels 200 m -- but the same test with a far plane
  short of the fog's reach showed the froxel path drawing *nothing* of a shaft past it: the last
  slice's light lists only hold lights whose cones meet that slice's boxes.
- **A moving light left a trail.** Each froxel keeps nine tenths of its last value (the history
  that hides the jitter), and with a still camera reads it in place, with no rejection at all. A
  light that moved, turned or went out left 0.9^n of itself behind: 81 % two frames later, 43 %
  eight frames later. The sweeping beam dragged a soft smear across the sky behind it.

The dynamic GI's hysteresis and the temporal filter were checked as other sources and are not
one: Fogbound runs with the dynamic probes off by default, the temporal filter clamps its history
to a variance box already, and a lamp moving over surfaces with no fog left no trail in the
captures.

Two constraints: the frame budget (Fogbound's GPU frame is about 6.4 ms on an RTX 4070 at 1600 x
900, of which the fog was 0.18-0.21 ms), and determinism. The fog reads its history in place when
the camera has not moved precisely because the reprojection's arithmetic did not repeat bit for
bit (the seasons parity row at frames 405 and 660), and anything added has to keep that.

## Decision

### Spot lights' shafts are integrated per pixel
The renderer picks up to eight spot lights a frame (`MAX_FOG_BEAMS`, the nearest to the camera,
only where there is fog and only on the Full tier) and hands them to a new pass, `fs_beams` in
`fog.wgsl`, drawn after the forward pass and the ink and before the rain, the hair and the
temporal filter. The froxels skip those lights -- the renderer flags them in `axis_y.w` of their
own uniform, a slot a spot light never used -- so a shaft is never counted twice.

Per pixel, the pass intersects the view ray with each cone (the forward nappe of the quadric,
cut by the plane through the apex and by the range sphere) and stops it at the scene's depth,
read from the depth target, or goes on past the far plane where there is none. Along the stretch
inside the cone it takes sixteen samples spaced evenly in the angle the ray subtends at the light
-- equiangular sampling (Kulla and Fajardo, 2012) -- which cancels the inverse square exactly, so
a ray down the length of a beam and a ray across it are both sampled where the light is. At each
sample: the same air the froxels see (`air_at`, with the cluster's fog-volume list), the same cone
and range window, one comparison tap of the light's shadow map, the Henyey-Greenstein phase, and
the transmittance to the camera read from the integrated froxel volume (continued past its 200 m
reach with the air the samples find). Where each pixel's samples sit in their steps comes from
interleaved gradient noise on the pixel and a Halton value on the frame counter: no state, so a
frame repeats, and the temporal filter averages successive frames' offsets.

The shaft's edge is then the cone's own falloff at full resolution: a clean cone at any distance
out to the light's range, whatever the cluster grid covers.

### The history is clamped to this frame's neighbourhood
The scatter pass now writes this frame's values to a volume of their own, and a resolve pass
(`cs_resolve`) blends them with last frame's after clamping the history, per channel, to the
least and the most of this frame's values in the froxel and its six face neighbours -- the box a
temporal filter clamps a pixel to. The neighbours are read through an 8 x 8 x 4 workgroup tile.
Fog that is still there is inside that box whatever the jitter did; light that has gone is not.
The in-place read for a still camera stays, and a minimum, a maximum and a clamp are exact, so
the pass repeats bit for bit.

Froxels are also sampled about their centres now: a froxel's sample was jittered about its
corner, which put the fog half a froxel (five pixels) up and to the left of what cast it.

## Consequences
- The beam at Lighthouse Point is a clean cone from the lantern out, from near the lighthouse,
  from the pier and from across the headland, and it leaves nothing behind as it turns.
- A point light that moves leaves nothing where it was after a frame (`tests/fog.rs`,
  `a_lamp_that_moves_through_fog_leaves_no_trail`: 0 % after two frames, from 81 %). Where it
  arrives, the core of its glow comes up at once and the rim, whose neighbourhood includes empty
  froxels that cannot tell new light from jitter, fades in as before: over 40 % after two frames
  and 85 % after eight (19 % and 57 % before).
- Cost on an RTX 4070 at 1600 x 900, Lighthouse Point: the fog pass 0.18-0.21 ms before and
  0.19-0.20 ms after, the beam pass 0.04-0.10 ms depending on how much of the screen the shaft
  crosses. The full 3 x 3 x 3 box would have been 0.075 ms more for a slightly looser clamp along
  diagonals.
- A spot light's shaft is added over everything the forward pass drew, including transparent
  surfaces in front of it, which the froxel fog dims and the shaft does not. Glass and particles
  in front of a beam are brighter than they should be by the beam behind them.
- Past eight spot lights in fog, the rest go through the froxels and draw as they always did.
  (No longer: ADR 0061 draws a shaft for every spot light, binned into screen tiles.)
- The Downlevel tier is unchanged: it has no froxels, and a lamp lights no cone there.
- Still open: a *point* light past a short far plane (the cluster grid's) but inside the fog's
  200 m reach is missing from the froxels' light lists, as spot lights were. No sample has a far
  plane that short; the fix is the fog volumes' (walk every light past the grid) or a reach
  clamped to the far plane.
