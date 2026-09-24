# ADR 0053: Toon shading in the lit shading, and ink outlines before the temporal filter

- **Status:** Accepted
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
shadow is **not** multiplied into the value that is banded. It is a step of its own
(`smoothstep(0.3, 0.7)` of the filtered shadow), ignored where n·l is below 0.1–0.4 and looked up
two cascade texels further out along the normal. Banding n·l·shadow drew the cascade's texels
along every sphere's core shadow: near the terminator a shadow map is least sure of itself, and a
hard band edge shows exactly the self-shadowing a PBR lobe hides.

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

### The ink goes in before the temporal filter, in scene light
The pass blends into the HDR target after the transparent surfaces, the rain, the hair and the
upscalers' reactive mask, and before TAA or the upscale. The jittered ink then sits under the
same jitter as the geometry it traces, and the filter resolves it like any other edge; drawn
after the resolve from jittered depth, a 1.6 px line moved by up to half a pixel a frame.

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
- Outlines are drawn after transparent surfaces, so an object behind glass or smoke is inked
  over it. Drawing them between the opaque and transparent passes would need the forward pass cut
  in two, which only the upscalers' frames do today.
- The ink is correct for SDR output. On an HDR display the tonemapper runs over the headroom and
  the ink is inverted for the SDR curve, so it comes out a little lighter.
- The bands are per light, so two suns of equal strength give four tones rather than three. A
  scene wanting a strict three-tone look keeps one directional light.
