# ADR 0070: An appearance override, and the moon as the key light

- **Status:** Accepted
- **Date:** 2026-09-30

## Context
Fogbound's fifth map, the Veilwood (`samples/fogbound_assets/DESIGN.md` §5, *Engine needs*), wants
four looks that are one model drawn differently for a while: the **Fetch**, a fog-made copy of the
player's own survivor (their face, hair and outfit under a fog-silver tint, never full colour so a
co-op partner cannot mistake it); the **ghosts**, the Waking kinds' own creatures drawn as fog on the
Dreaming side; a **moon-pinned Hollow**, tinted while the moon holds it; and the **Veil's dissolve**,
the ending side's pieces fading out over a second and a quarter as the wood turns. Without an engine
feature each is a second set of assets: ghost prefabs with transparent materials of their own, a
shared fog material that keeps only the player's shape, and the turn's swap hidden under a flash.

What they have in common is a colour laid over the model's own materials and a share of its pixels.
Blending would do the second but not on these models: a creature is many overlapping pieces, a
transparent pass sorts by object rather than by pixel, draws no depth, casts no shadow and gets no
ink, and a cel-shaded game without its outline on a monster is a different game.

The same map lights its night by the moon: there is no `sun` in the scene, and the cel look needs
cast shadows from the key light.

## Decision

### `Appearance`, reachable by name
`ackee_render::Appearance { tint: [f32; 4], opacity: f32, dither: u32 }` on an entity applies to the
entity and every descendant that has none of its own: **the nearest one wins**, and a descendant can
carry a plain one (`Appearance::PLAIN`) to be drawn as it is under a tinted parent. It covers meshes,
skinned meshes (both skinning paths, morphs and cloth copies) and virtual meshes; not lights,
particles, sprites, hair strands or terrain. Gameplay reaches it through the engine-component
registry as `Appearance.tint` (a colour), `Appearance.opacity` and `Appearance.dither`, with the
usual `set_field`, from Rust and C++ alike: every live entity reads the plain values, and writing a
field adds the component. No ABI change, no scene field. A write of the value already there marks
nothing changed.

- **`tint`**: rgb multiplies the material's base colour (white leaves it), then the fourth component
  says how much of the result the tint colour replaces: 0 is a plain multiply, 1 the surface flat in
  the tint's colour, lit as before. A fog look is a pale tint at a third: the painting stays under it.
  Emissive light is the material's own, so a ghost's ember heart stays ember.
- **`opacity`**: the share of the surface's pixels drawn, by an **ordered dither in the opaque
  passes**: the 4x4 pattern the level-of-detail crossfade already uses. A surface keeps that share of
  the cells and discards the rest, so nothing is sorted, depth is written, the pre-pass and the
  forward pass keep the same cells, and the crossfade between two levels still splits the kept cells
  exactly between them (the opacity is tested first, the crossfade within what it kept). At 0 the
  entity is left out of every view, shadow and bounce of light, as a switched-off one is; its cloth
  is still simulated, so a cape that fades back in is where it should be.
- **`dither`**: which cells a fraction keeps first, 0 to 15. Two ghosts at one opacity with different
  offsets interleave; the pieces of one model keep one offset, so a shirt's gaps do not show the body
  under it.

**Temporal.** Where a temporal filter resolves the frames (TAA, FSR, DLSS, or an offline capture's
jitter), the pattern turns each frame through its sixteen cells, and the filter resolves the kept
cells into a see-through surface. Without one the pattern holds still -- a screen door rather than a
shimmer. The phase is one number for every pass: the frame uniform's `debug.y`, the pre-pass view's
`wind_time.z` and the shadow views' `wind_time.y`, added to the offset in the vertex stage where the
pass's own uniform is visible only there.

**Shadows follow the coverage.** A caster under an opacity keeps the same share of the map's texels:
the shadow pass has a third mode beside opaque and masked, *dithered*, which draws an opaque material
through the masked vertex stage (it hands the coverage on) and a fragment stage that discards by the
dither; a masked material's own stage tests both. Filtered, a half-opacity block casts a
half-strength shadow.

**Outlines follow the coverage.** The ink is found on the pre-pass's depth, where a dithered surface's
gaps are pixels of whatever is behind it, each of which would read as a silhouette. The pre-pass
writes the surface's opacity into the alpha of its scatter target (1 everywhere else, which is what it
always wrote), and the outline pass reads it: where any of its taps lands on a dithered surface, the
taps are read with the gaps closed -- a pixel off the surface with two or more of its four neighbours
on it, and nearer, stands for the nearest of them -- so the surface is ringed where it stands (a pixel
out at most) and its face is not. The ink thins with the opacity (all of it from about a half, none
below a sixth, where the cells are too far apart to close). Where no tap lands on one, none of this
runs and the line is the one it always was.

### How a draw carries it
The object buffer is full (the Downlevel chunk is exactly the 16 KiB a uniform block is promised), and
the override rides where the view-model flag and the crossfade already do: in the normal matrix's
fourth components, which no shader reads as a matrix (every one takes the upper 3x3 or multiplies a
direction with a zero w and keeps the xyz). Columns 0 to 2 carry one minus the tint's colour, column
3's w its share, and column 3's z `(1 - opacity) + 2 * dither`, negated and less one for a view model.
Every value is **zero for no override**, and so are the two flat varyings the vertex stages hand the
fragment stage (`appearance` and `coverage` in `VertexOut` and the pre-pass's `MotionOut`), so a
vertex stage that never sets them -- foliage, the meshlet paths -- draws exactly what it drew.

A draw under an override takes the classic vertex path, as a swaying or view-model material does:
the GPU-driven path culls and emits without a fragment stage of its own in the shadow views.

Virtual models draw a visibility buffer: in a frame with one under an opacity, the raster and the
cascades use a second pair of pipelines whose fragment stage discards by the dither, so the
resolve, the pre-pass and the outline see the cells the vertex path would draw; the compute
rasterizer stands aside for that frame. A discard costs every model in a pass its early depth test,
so the frames without one keep the pipelines that have none.

The renderer resolves the overrides down the hierarchy into a map from entity to override, shared
with the frame by `Arc`. While any override is in force it walks the overridden subtrees every frame
(the map is keyed by entity, and a different world handed to the same renderer reuses the numbers);
with none, it costs a scan of an empty query.

### The moon as the key light
The renderer's main light is the `sun` where a scene has one, else the first light with shadows. A
scene with no `sun` whose `moon` casts shadows therefore already gave the moon the cascades -- but the
atmosphere was handed the main light as its sun, and drew a day sky lit from the moon's direction,
with a sun's disc where the moon was and no stars. Now, where the main light is a moon and not a sun,
the sky is given no sun at all (a direction straight down and no light from it, the night a sun far
under the horizon draws) and the moon as the moon: its disc, its own scattering and the stars. The
cascades, the shading, the clouds and the hair keep it as the key light. Scenes with a sun are
untouched.

## Consequences
- With no override anywhere, every frame is the frame it was, byte for byte (the parity samples and
  Fogbound's maps): the encodings are zero, the plain paths are untouched, and the outline's extra
  reads decide nothing.
- An overridden draw costs what a crossfading one costs, plus the classic vertex path where it would
  have been GPU-driven; a frame with an overridden virtual model loses early depth in its virtual
  raster. Neither is free at scale; both are fine for a few creatures and a dissolve.
- The ray-traced scene (reflections, the voxel clipmap) sees an overridden mesh as it is, untinted
  and whole, until its opacity is 0. The Veilwood uses neither for anything that matters.
- The opacity is a dither, not a blend: without a temporal filter a half-opacity surface is a visible
  screen door, and at very low opacities its ink is gone rather than thinned. A game that needs real
  translucency keeps a transparent material.
- Tests: `crates/ackee_render/tests/appearance.rs` (both tiers, both APIs: a plain override is no
  override; the tint is the colour a material of that colour draws, toon shading included; the
  nearest override wins; the opacity keeps its share and its offset other cells; nothing is drawn or
  cast at 0; the shadow thins; a skinned model and a virtual model take it; the ink rings a dithered
  surface and not its gaps; TAA resolves it), `crates/ackee_render/tests/moon_key.rs` (a sunless night
  draws the night sky byte for byte, the moon casts on both tiers) and the registry's own test.
