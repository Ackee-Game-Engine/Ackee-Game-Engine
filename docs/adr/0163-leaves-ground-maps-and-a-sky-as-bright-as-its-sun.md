# ADR 0163: Leaves, ground maps and a sky as bright as its sun

- **Status:** Accepted
- **Date:** 2026-12-19
- **Builds on:** [ADR 0028](0028-terrain.md) (terrain and its foliage),
  [ADR 0040](0040-atmosphere-and-volumetrics.md) (the sky lights the scene)

## Context

A wood seen from a vehicle a few hundred metres off was a black cut-out against the sky, and the
ground under it one flat, repeating sheet. Four separate things made it so.

- **A fault.** A leaf card often holds two triangles back to back with one normal between them, so
  that a single-sided material shows it from both sides. Over the pre-pass's depth (`depth_reuse`)
  the foliage was drawn without culling. Both triangles lie at the same depth, the second passes
  the `LessEqual` test, and it was the one facing away: its normal was turned round and the leaf
  was lit from its dark side. The impostor bake drew both faces too, and kept whichever came first.
- **A leaf was a plank.** The sun behind it did nothing, and the inside of a crown was as open to
  the sky as its rim.
- **The sky was dim for its sun.** A surface facing a light of intensity 1 reflects its whole
  colour: the engine's lights leave out the division by pi, as many do. The computed sky is in
  true radiance for a sun of that irradiance, so against the surfaces under it the sky, its haze
  and the light it puts in a shadow were a third of what they are outdoors.
- **The ground had one scale.** Layers repeat every few metres to the horizon, where their mips are
  one colour. The macro noise only varied brightness, the grass on it did not follow, and past the
  last shadow cascade nothing under a tree was darker than the open field.
- **The picture was encoded twice.** AgX's fit answers in display code values, and the surface
  encoded them again: middle grey showed at 187 of 255, and no shadow was dark.

## Decision

### The same faces with and without the pre-pass's depth

Foliage culls by its material's `double_sided` in the forward pass over the pre-pass's depth, in
the pre-pass, and in the impostor bake, as it always did in the plain forward pass. Half of every
card's triangles now leave before they are rasterized.

### `leaf` on a foliage layer

Four shares, each 0 by default, and all 0 is the shading every layer had:

- `translucency`: the sun coming through, with some wrapped past the terminator and a lobe towards
  the sun. It is tinted from the leaf's own colour, yellower, so there is no second texture.
- `occlusion`: how much the mesh's second UV set counts, whose x is the share of the sky a vertex
  sees. The tool that builds the crown knows it; screen-space occlusion reaches a metre and cannot.
  An impostor's bake takes it into the colour.
- `variation`: brightness and hue by where a plant stands, hashed, with nothing stored.
- `ground`: how much of the ground map's colour under it the plant takes.

A layer that lets light through also takes little of the screen-space contact shadow, which is
marched for solid things: among blades of grass it finds a blade everywhere, and one stem in three
came out grey in the march's own dither. Its impostor mirrors a fifth of what a flat surface would
and is cut out at three tenths of a texel, not half, so that the thin top of a conifer holds together.

An impostor may name the `level` of detail it is baked from. The last level, still the default, is a
few large cards and its picture a blob; an impostor costs the same to draw whatever it was baked from.

They are the layer's, in the uniform its wind is in, not the material's: the same material on a
rock keeps its shading, and the impostor, which has no material, reads the same numbers.

### `ground_map` and `far_scale` on a terrain

One picture over the whole terrain. rgb multiplies the layers, one half leaving them alone; alpha is
how much of the sky the ground sees, and takes over from the shadows where the cascades end. A tool
can put there what no tiling layer holds: a field's own colour, a damp hollow, the shade of a wood.
`far_scale` lays the layers' textures that many times larger in the distance, blended over 30 to
58 m; past that one sample does, so the far ground costs what it did.

`specular` scales the ground's reflectance. Every layer had a smooth dielectric's 4 %, which at a
grazing angle into a low sun bleached whole meadows white; a field scatters that light among its
blades. It is the terrain's and not a layer's, because the eight layers' uniform is full and one number
does for a landscape.

The map is uploaded whole and does not stream: the terrain and its foliage hold their own views of it.

### `brightness` on a sky

A factor on the sky, its haze, its clouds and the moon, 1 by default. At 3.14 a sky is as bright for
its surfaces as a real one. The default stays at 1 because every scene's exposure and grade was made
against the dimmer sky; changing it would change every game's picture.

### `billow` on volumetric clouds

A deck's edges were cut back by a quarter at most and the sky lit every side of it alike, so a
cumulus was a smooth white blob. `billow`, 0 by default, cuts deeper with the same detail volume and
takes away most of the even fill, the base's first. It adds no texture read.

## Alternatives considered

- **Draw the cards once and mark the materials double-sided.** It cures the fault for one game's
  meshes, and the normal of a leaf seen from behind still turns from the sun, which a soft crown
  normal must not.
- **The material's subsurface model for leaves.** It brings the screen-space blur and a thickness
  map a pixel, and foliage never takes the blur. The leaf's term is a dozen instructions.
- **A virtual texture for the ground.** It would hold everything a ground map does at full
  resolution, and is a streaming system. A 2048 px map over 8 km is four metres a texel, as fine as
  the splat it multiplies.
- **Dividing the lights by pi instead of brightening the sky.** Right on paper, and it would change
  every scene, material and test there is.

## Consequences

- No change to the scripting ABI. `*.foliage.ron` gains `leaf`, `*.terrain.ron` gains `far_scale`,
  `specular` and `ground_map`, `sky_atmosphere` gains `brightness` and
  `volumetric_clouds` gains `billow`, all optional.
- Foliage under `depth_reuse` and every scene graded with `AgX` look different, because they were
  wrong. Nothing else changes until a scene asks.
