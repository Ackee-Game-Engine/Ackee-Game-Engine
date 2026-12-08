# ADR 0053: Toon shading in the lit shading, and ink outlines before the temporal filter

- **Status:** Accepted; a lamp's painted highlight replaced by
  [ADR 0061](0061-a-shaft-for-every-spot-light.md) (directional lights keep it)
- **Date:** 2026-09-24

## Context
Fogbound (`samples/fogbound_assets/DESIGN.md`, sections 1 and 7) is a cel-shaded game with a
painterly look: three soft-edged bands of light, a cool violet-blue shadow side, a thin warm rim,
one hard glint on wet or metal surfaces, and inked silhouettes about 1.6 px wide at 1080p that the
fog swallows by 60 m. It asked for both as engine features rather than a post filter, because a
filter over the lit frame cannot tell a band of light from a band of paint and a game should not
have to write its own forward shader to get the look.

Three constraints shaped the design. A scene without either feature has to render byte for byte
what it rendered before, on every path. The look has to work on every lit path — vertex,
meshlet, virtual geometry, skinned, masked, transparent, foliage, terrain — and on both tiers.
And an outline drawn over a jittered frame after TAA would crawl by half a pixel every frame.

## Decision

### The bands are cut per light, inside the lit shading
Every opaque path shades through `shade_lit` (`common/forward_shading.wgsl`) and the terrain
through its own copy of the same light loop, so toon shading is a branch there, driven by three
vectors appended to the frame uniform (`toon`, `toon_shadow`, `toon_rim`) — no new pipeline, no
new binding, and zeros for a scene without it, which is the branch it always took. A material
opts out through a flag in a uniform slot that was already zero (`character_extra.w`); skin,
eyes and teeth keep their own shading.

Each light is banded on its own: n·l cut into `bands` steps with `softness`-wide smoothstep
edges, the first just past the terminator (0.1) and the rest spread evenly up to 0.85. The
shadow is **not** multiplied into the value that is banded. Banding n·l·shadow drew the cascade's
texels along every sphere's core shadow: near the terminator a shadow map is least sure of
itself, and a hard band edge shows exactly the self-shadowing a PBR lobe hides. It is a step of
its own instead — the middle of the filtered penumbra, four times `softness` wide (0.3–0.7 at the
default), so a hard toon look has hard shadows — looked up 3.5 texels of whichever cascade it
reads out along the normal (the physical shading's 1.5 plus two).

Where the shadow is believed is decided by the triangle, not by n·l. What draws a stair along a
core shadow is a smooth-shaded surface near its terminator: a facet there already faces away
from the light while the interpolated normal it is shaded with still faces it, and the map puts
the facet in shadow facet by facet. The shader measures how far that normal leans from the
facet it is drawn on (the facet's normal is the cross product of the position's screen
derivatives), and lets the shadow go below a geometric n·l equal to the lean, believing it fully
0.1 past it. A facet is sure to face the light past that point, so a convex surface cannot
shadow itself there; everything the gate drops is in the darkest band anyway. A flat receiver
leans nowhere and takes cast shadows at any n·l the sun reaches.

*Revised the same day.* The first version ignored the shadow wherever n·l was below 0.1 and only
partly believed it up to 0.4. Under a golden-hour sun nine degrees up a street has n·l ≈ 0.16,
so buildings, trees and cars cast nothing on the ground — the most characterful thing about a
low sun. Part of what that fade had been hiding was not the cascades but the contact march,
which had two bugs of its own, fixed with it: its light direction was turned into view space by
the camera's transform rather than the view (so on a turned camera it marched the wrong way,
shadowing the lit side of rounded objects, and on some views all of the floor), and it set off
from the depth buffer's own surface, so on a floor seen at a grazing angle under a low sun it
found the floor in front of itself and shadowed everything past a few metres. It now starts
lifted along a normal rebuilt from the depth, by half a pixel's width plus a pixel's width times
how edge-on the surface is seen. The contact test in `tests/soft_shadows.rs` had been passing
on the first bug — the whole floor went dark, which a mean brightness reads as a found gap — and
now keeps its slab out of the cascades and asks for a line along its edge and nothing else.

The unlit side of a directional light keeps `shadow_tint × shadow_floor` of the light; a lamp's
keeps nothing, or it would light the far side of the wall it is behind. A lamp's range window
and inverse square stay smooth, so its pool is banded by how it meets a surface rather than in
rings. The ambient terms are untouched: they are already soft, and flattening them read as flat
colour rather than paint. The specular lobe becomes one smoothstepped disc on n·h, scaled by the
square of the smoothness — squared rather than linear, so a painted plank at roughness 0.85 has
next to none and wet stone or brass has one. Metals keep 60 % of their albedo in the bands, or a
brass lamp is a black mirror. The rim is a fresnel band gated by how fast the geometry normal
turns across a pixel (its screen derivatives), which is what separates a silhouette from a floor
seen edge on — both have a grazing view. Rect and disc lights keep physical shading.

### The ink is found on the inverse depth, from the pre-pass
Outlines read the depth and normal pre-pass the screen-space effects already share (both tiers
have it; asking for outlines asks for it). A **silhouette** is the second difference of the
inverse depth across four axes, relative to the nearest tap. The inverse depth is affine in
screen space on any plane, so the second difference is zero on a floor however grazing the view
— first differences or a relative depth threshold ink every distant floor. The sky's inverse
depth is zero, so everything against it is outlined. A **crease** is the difference between how
far the normal turns towards the two neighbours: a cube's edge turns one way only, a sphere's
limb turns as fast but evenly, and only the first is ink. A line narrower than two pixels goes on
the near side of a silhouette first, since two half-covered pixels read as grey.

### The ink goes in over the opaque scene, before the temporal filter, in scene light
The pass blends into the HDR target between the opaque scene and everything that blends over
it: the forward pass draws the opaque surfaces and the sky and ends, the outlines are drawn, and
a second forward pass draws the transparent surfaces, the sprites and the particles over the
ink, with the rain and the hair after it as before. An upscaler keeps its copy of the opaque
scene at the start of that second pass, ink included. All of it is before TAA or the upscale.
The jittered ink then sits under the same jitter as the geometry it traces, and the filter
resolves it like any other edge; drawn after the resolve from jittered depth, a 1.6 px line
moved by up to half a pixel a frame.

*Revised 2026-09-25.* The pass first went in after the transparent surfaces, the rain and the
hair, reading only the opaque pre-pass, so the ink of an opaque surface was drawn over whatever
blended in front of it: in Fogbound the edges of the buildings showed through a flamethrower's
flame, explosion smoke, spore clouds, glass and fog-volume particles. It now sits between the
opaque and blended halves of the frame, where each blended thing covers the ink behind it by
its own alpha — exactly what it does to the surface the ink is on. The other way to get that,
keeping the order and weighting the ink by one minus a transparent coverage every blended pass
would also have to write, costs a target and a blend state on each of those passes and still
gets additive particles wrong (they add light, they have no coverage); the cut was already made
for the upscalers' reactive mask. Nothing about the jitter changes: both halves are before the
temporal filter. The fog is unchanged too, since the ink is fogged in its own shader at the
nearest tap's distance, and so are view models: they are opaque and inked with the rest of the
opaque scene, and a world surface that blends is drawn behind them by the depth test.

The price is that the ink passes through the exposure, the white balance and the tonemapper. It
is pre-inverted for them on the CPU each frame — the display colour, through Newton steps on
`grading::apply` (the curves mix channels), divided by the white balance — and divided by the
exposure in the shader, reading the meter's 1×1 texture where the scene is metered. The grade
after the curve is not inverted: the ink takes the scene's look. It then goes through the froxel
fog and the aerial haze at the nearest tap's distance, as the surface under it did, and fades
between `fade_start` and `fade_end`.

`outline: None` leaves the pass out of the frame graph, and its pipeline is built on the first
frame that asks for it (and dropped when the shaders are rebuilt), so a renderer that never
draws outlines never compiles the shader.

### Scene, volumes and gameplay
`EnvironmentDesc::toon` and `::outline` are `Option`s, skipped when `None`. Render profiles
override them as effects (`Off` / `On(settings)`); where both sides are on the numbers blend and
the band count switches at half weight. `toon` and `outline` are graphics settings by name, laid
over the blend like `ambient_occlusion`.

## Consequences
- Scenes without either render the same bytes: the new uniform vectors are zero, the material
  flag is the zero it was, and the pass is not in the graph.
- Measured at 1080p on an RTX 4070 (Vulkan): the outline pass costs about 0.10 ms, and toon
  shading adds under 0.01 ms to the forward pass. Vulkan and D3D12 agree to 2/255.
- With outlines the forward pass is cut in two, around the outline pass, as it is for an
  upscaler's reactive mask; without them it is the one pass it was.
- Only opaque surfaces are inked (the pre-pass has nothing else), and whatever blends is drawn
  over the ink. Where a line is wider than a pixel, the part on the far side of a silhouette
  lies on the background, and smoke between the object and that background covers it with the
  background. At the default 1.6 px the line is mostly on the object's own side.
- The ink is correct for SDR output. On an HDR display the tonemapper runs over the headroom and
  the ink is inverted for the SDR curve, so it comes out a little lighter.
- The bands are per light, so two suns of equal strength give four tones rather than three. A
  scene wanting a strict three-tone look keeps one directional light.
