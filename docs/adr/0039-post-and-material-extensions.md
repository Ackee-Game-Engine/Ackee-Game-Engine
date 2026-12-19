# ADR 0039: A display-referred tail, and a material that is layers rather than a slab

- **Status:** Accepted; amended 2026-10-27 by [ADR 0117](0117-material-graphs.md) (material graphs)
- **Date:** 2026-09-18

Two decisions that look unrelated and are the same one: the renderer had a single answer where
the thing being described has several, and both halves of the frame — what a surface is, and what
happens to the light after it leaves — needed to become a stack instead of a value.

## Context

**The tail.** Post-processing was bloom, an exposure multiply and Narkowicz's ACES fit, straight
into the window. That is one look, and a scene that wanted another had to have its textures
regraded. Worse, it conflated two different things under "tonemapping": the curve that maps scene
light to display values, and everything a colourist does afterwards. They are not the same
operation and they do not commute — a lift applies to the picture, not to scene light, and a
lookup table is written against display values, so a table applied before the curve means
nothing at all.

**The surface.** Every material was metallic-roughness with five maps: one specular lobe, one
dielectric reflectance hard-coded at 0.04, and nothing behind the surface. Clear lacquer over car
paint is two lobes with different roughnesses. Cloth is a retroreflective lobe the GGX
distribution does not have. Glass is light that keeps going. Skin is light that goes *in*. glTF
already describes all of these in extensions that exporters already write, so the models were
arriving with the information and the renderer was discarding it.

## Decision

### The tail has an order, and the order is the argument
Exposure, then tonemap, then grade, then the lens and film effects, then dither and quantize.
That is the order a colourist expects and it is the only one in which a lookup table is
meaningful. `ackee_render::grading` owns everything from the curve onward; `camera_effects` owns
depth of field and motion blur, which sit *before* this, after TAA, because a blur fed into the
temporal history feeds back into itself and the frame melts. Between those two, motion blur runs
first: a lens blurs light that the shutter has already smeared, and not the other way round.

### Four curves, and the first one is bit-identical to what was there
`Aces` is Narkowicz's fit, unchanged. `AgX` desaturates towards white instead of hue-shifting, so
a bright blue light stays blue rather than going magenta. Its curve answers in display code values,
which are decoded (a power of 2.2) because the surface encodes every curve's answer; until
[ADR 0163](0163-leaves-ground-maps-and-a-sky-as-bright-as-its-sun.md) they were not, and its pictures
were encoded twice. `Neutral` is the Khronos PBR neutral
curve, for a picture that must match a reference. `Clamp` is no curve, which is what a 2D game
wants. The grading defaults are neutral and the film effects are off, so a scene that says
nothing renders byte for byte what it rendered before — which is the property every one of this
phase's features is held to, and the reason the phase could be built in fourteen steps without a
golden-image update in any of them.

### The material is a base slab with optional layers, switched by uniform flags
`KHR_materials_clearcoat`, `sheen`, `specular`, `ior`, `emissive_strength`, `anisotropy`,
`transmission` with `volume`, and `iridescence` become fields of `MaterialLayersDesc`, each
defaulting to the value that means *this layer is not there*. The shading is Substrate's idea
rather than Substrate's implementation: one `Lit` fragment entry point that branches on uniform
flags, **not** a pipeline per combination. Eight optional layers is 256 pipelines if they are
permutations, and the branches are uniform across a draw, so the hardware takes one side of each
and the cost is the layers a material actually has.

### Subsurface scattering rides in the pre-pass's spare channel
Which pixels share a diffusion profile has to be known per pixel before the blur, and the depth
and motion pre-pass already writes an `Rgba8Unorm` target with the octahedral normal and the
roughness — with a channel spare. A profile index goes there. Full blurs the lit frame across
pixels sharing a profile with a separable approximation of Burley's normalized diffusion;
Downlevel, which has no second pass to spare, wraps the lighting round the terminator instead:
the same idea done in one place rather than across a neighbourhood.

### Parallax and the detail normal are Full-tier slots on the material
A height map the eye walks, and a tangent-space normal tiled at a scale of its own for the grain
a base normal map has no resolution for. Both are the Full tier's, because the Downlevel tier's
budget is sixteen sampled textures per stage and it is already at it.

## Consequences
The `Lit` fragment shader is long and branchy, and that is the deliberate trade against a
pipeline explosion. The material uniform grew by five `vec4`s and three texture bindings, which
is what pushed the Downlevel tier to its sampled-texture limit and is why decals, the aerial
perspective table, the fog volume, parallax and the detail normal are all Full-tier: the budget
was spent here.

## Alternatives considered
- **Grading before the curve.** Where a naive implementation puts it, and it makes a lookup
  table meaningless and a lift into a change in scene light.
- **A pipeline per layer combination.** Correct, and 256 pipelines, each compiled the first time
  a material needs it, for branches that are uniform across the draw anyway.
- **Deferred shading, to get decals and subsurface for free.** A much larger change than this
  phase, and it would cost the transparency and the MSAA-free forward path the renderer is built
  around. Decals became a per-fragment loop instead (in `decals.rs`), and subsurface took the pre-pass channel. *Update 2026-12-08:* [ADR 0069](0069-a-deferred-pipeline-beside-the-forward-one.md)
  (Phase 72) adds a deferred pipeline beside the forward one.
- **Screen-space subsurface on Downlevel too.** It needs a full-resolution copy of the lit frame
  and two more passes. Wrapped lighting is the standing approximation and it is one line in the
  shading.
- **A height map that displaces real geometry.** Correct, and it needs tessellation the Downlevel
  tier has no answer for; parallax is the approximation that costs texture fetches instead of
  triangles.

## Amendment (2026-10-27): material graphs beside the layers

Phase 74 adds material graphs ([ADR 0117](0117-material-graphs.md)). A graph fills a fixed
`SurfaceInputs` (base colour, normal, roughness, metallic, occlusion, emissive, opacity and mask,
subsurface colour, clear coat, anisotropy, a bounded offset), and the material's
`material_surface` adapter hands that to the same layered shading this ADR describes. The decision
here stands for the layers: a graph's clear coat and anisotropy turn on the matching layer flags,
and the shading branches on them as it does for a template. What changes is the "pipeline per
combination" alternative rejected above. A graph *is* a pipeline set of its own, built when it is
registered, because its code differs. Instances of a graph share it, as layer combinations share
a template's.
