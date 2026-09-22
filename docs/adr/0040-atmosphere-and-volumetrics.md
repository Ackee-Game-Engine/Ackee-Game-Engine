# ADR 0040: The sky is computed, and the air between things is a volume

- **Status:** Accepted
- **Date:** 2026-09-18

## Context
The sky was an equirectangular HDR image, cooked once into a skybox cube, a GGX-prefiltered
specular cube and L2 spherical harmonics. It is a good sky and it is a *photograph*: the sun is
wherever it was when the photograph was taken, and moving the scene's directional light moves
the shadows without moving the sun in the picture. A time of day is then a set of images and a
cross-fade between them, and the light in the scene and the light in the sky agree only as
carefully as someone matched them.

The air had the same problem one step closer. There was no fog at all, and the usual first
answer — an exponential falloff applied per pixel at the end of the frame — cannot produce the
two things fog is actually *for*: a shaft of light through a window, and the cone under a lamp.
Both are the light that scatters towards the eye from places the eye is not looking at, which a
function of the pixel's own depth has no way to know.

Phase 21 is weather and time of day. Neither is buildable on a photograph.

## Decision

### Hillaire's model, four tables, rebuilt every frame on both tiers
`sky_atmosphere` on an entity replaces the image with scattering coefficients. The model is
Hillaire (2020) and the tables are:

| table | size | what it holds |
|---|---|---|
| transmittance | 256×64 | what survives the trip out of the air, by altitude and angle |
| multiple scattering | 32×32 | light that has already bounced, as a factor |
| sky view | 256×128, 8 mips | the sky itself, lat-long, horizon stretched |
| aerial perspective | 32×32×32 | what the air between here and there adds and takes |

Each reads the ones above it, so they run in that order. The whole chain is about three million
ray-march steps spread over four tiny targets, which is why **both tiers build them with
fragment passes**: the Full tier could use compute and would save under a tenth of a millisecond
on tables this size, and one code path is worth more than that. The aerial perspective table is
the exception and is Full-only — it is a 3D texture, and the Downlevel tier's sampled-texture
budget is spent.

**The sky lights the scene.** The specular cube and the spherical harmonics are re-derived from
the sky-view table rather than from a cooked environment, so a procedural sky needs no bake and
the light in the scene is the same light that is in the picture, by construction. The ambient
term takes eight cosine-weighted taps of a low mip of the sky view — the last mip is two texels,
the sky averaged over each half of the world.

`ackee_asset::atmosphere` implements the same model on the CPU, for `ackee_bake` and for the
tests. That is what makes "the GPU sky is right" a checkable statement rather than an opinion:
zenith and horizon radiance at three solar elevations agree with the CPU model within 2 %.

### The sampler is clamped on every axis, and this is not a detail
The sky-view table's u axis is a cosine, so `Repeat` wraps µ = 1 (straight up) round to µ = −1
(straight down, into the ground). The result is a sky that is subtly too dark at noon and
perfectly plausible at every other hour, which is the worst kind of wrong. Every axis of every
atmosphere table clamps.

### The planet ends the sky's rays and nobody else's
The model's planet is a smooth ball, and a ray of the sky-view table that meets it stops there
and takes the ball's sunlit ground. The aerial perspective table shares the march and must not
share that: the ray in front of a surface is ended by the scene, which has already been shaded
and shadowed, and the ball's ground knows nothing of either. It did share it, and the light
landed on the floor of a closed room — in froxel-sized squares, because a scene near the origin
puts the camera at sea level, *on* the ball, where the distance to the ground is zero and was
computed as `−rµ − √(r²(µ² − 1) + R²)`: the difference of two numbers near forty million, which
is a metre of rounding either way and differs by backend. So the aerial march ignores the
planet, and the distance to the ground is the product of the roots over the farther one,
`(r − R)(r + R) / (−rµ + √…)`, which is exactly zero on the ground — where a ray that travels
no distance still sees the ground, rather than nothing. The same rounding had striped the
sky-view table black under the horizon, which a wet floor reflects. The CPU model takes both
changes, as it must.

### Fog is a froxel volume, and the Full tier's
Wronski's form: 160×90×64 froxels over the frustum out to 200 m, filled by injecting the sun
through the cascades, the clustered lights through their shadows and the height fog, then
integrated along depth into in-scattering and transmittance. A jitter hides the grid and a
temporal reprojection with a high history blend smooths the jitter away. Applied to opaque,
transparent, particles and the sky, which is what gives the shafts and the cone.

Downlevel gets analytic exponential height fog with a single-scatter sun term: the same fog
without the shadows in it. No god rays, and a lamp lights no cone. That is a real difference
between the tiers and it is stated rather than papered over — a storage-texture volume written
by compute is exactly what the Downlevel tier does not have.

### Fog volumes add, they do not replace
A `fog_volume` box or sphere adds its fog to whatever the scene already has there. A volume that
replaced would make two overlapping volumes a question with no good answer, and a scene's own
fog would stop applying wherever anyone put a volume — the same argument that makes a render
profile a set of overrides (ADR 0037), coming out the other way because fog is a quantity of
stuff rather than a setting.

## Consequences
The frame's binding set grew by five: the sky view table and its sampler, the aerial perspective
volume, the fog volume, and the shadow tint array. Three of those are Full-tier only, which is
most of why the tier split in this phase falls where it does.

Density zero is no fog and takes the fog passes out of the graph entirely, so a scene that does
not ask for fog renders byte for byte what it did — which the tests assert directly rather than
by inspection.

## Alternatives considered
- **Keeping the HDR sky and cross-fading images for time of day.** What the phase replaces. It
  needs an image per hour, the sun in the picture and the sun in the scene agree only by hand,
  and Phase 21's weather has nothing to interpolate.
- **Compute for the tables on Full.** Measured, and it saves under a tenth of a millisecond.
  Two code paths for the sky is a worse trade than that.
- **Per-pixel exponential fog.** Cheap, and structurally unable to produce a shaft or a cone.
  It is what the Downlevel tier gets, and the Downlevel tier is a fallback.
- **Ray-marching the fog per pixel instead of a froxel volume.** Better looking and it scales
  with resolution rather than with the volume; the froxel grid amortizes the light lookups
  across everything that shares a froxel, which is the whole reason the technique exists.
- **Fog volumes that replace rather than add.** No good answer where two overlap, and it breaks
  the scene's own fog wherever a volume is placed.
- **A second sky model (Preetham, Hosek-Wilkie) for the Downlevel tier.** Cheaper and it is a
  different sky, so the two tiers would disagree about what the scene looks like. The tables are
  small enough that Downlevel builds the real ones.
