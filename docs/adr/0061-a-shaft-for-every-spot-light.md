# ADR 0061: A shaft for every spot light in the fog

- **Status:** Accepted
- **Date:** 2026-09-29

## Context
[ADR 0054](0054-spot-light-beams-and-fog-history-clamp.md) drew a spot light's shaft through the
fog per pixel (`fs_beams` in `fog.wgsl`) instead of through the 160 x 90 x 64 froxels, whose
ten-pixel cells draw a narrow cone's edge as a staircase. It drew **eight** of them, the nearest to
the camera: every pixel walked all eight, and the ninth spot light on went through the froxels as
a row of squares. Fogbound worked round the cap: Lighthouse Point kept four of its ten lamp posts
as point lights so that the flashlight and the lighthouse's beam always had two of the eight.

The request was to lift the cap to the engine's theoretical limit. Two things fix that limit:
- **The frame's lights.** A beam is a light in the frame's light buffer, so a frame has at most
  `FULL_LIGHTS`, 4,096 ([ADR 0017](0017-clustered-forward-shading.md)'s
  Full-tier budget, after frustum culling and the dark lights of
  [ADR 0060](0060-bus-reverb-and-dark-lights.md)).
- **What a pixel can afford.** Walking 4,096 beams a pixel is not a frame. The cost has to follow
  how many shafts a pixel actually looks through.

Three other faults were reported beside it, from the same screenshots:
- A **bright round blob** on the road under each of Fogbound's street lamps in the fog bank.
- **Blotchy patches on large untextured floors**, plainest in Shaft Nine's mine.
- The lamp glows on Fogbound's map cards still sat at the old lanterns' height.

## Decision

### Every spot light in view with fog along it is a beam
The renderer hands the fog every spot light of the frame (`fog::select_beams`) and flags each in
its own uniform, so the froxels leave all of them to the beams — there is no froxel fallback and
no distant tier. A spot light is drawn if the sphere round its cone (Wronski's, the smaller of the
two that hold a cone of that angle) is inside the view's four sides and in front of its near
plane — not its far plane, since a shaft goes on past it — and if there is fog along it: the
height fog at the sphere's lowest point, or a fog volume the sphere touches, above the density at
which `fog.wgsl` takes air as empty. A cone out of view or in clear air scatters nothing the
camera sees, and the froxels would not have drawn it either.

### Binned into 32-pixel tiles
A compute pass (`cs_bin_beams`, a 64-thread workgroup a tile, before the beams are drawn) lists
for each tile of the screen the beams that can reach the scene there. The tile is the pyramid
from the camera through its corners, ended at its farthest depth (the largest depth of its
pixels, an atomic maximum; none where a pixel is sky). A beam is listed where its sphere meets
that and, for cones up to sixty degrees across, where no side of the tile has the whole cone —
flat-ended at its range — outside it. The beams are tested sixty-four at a time and packed by a
prefix sum across the workgroup, so each list is in the frame's order whichever thread finishes
first. `fs_beams` walks its tile's list and nothing else.

The clustered light grid was the other candidate. Its lists are per froxel-shaped cluster, and a
view ray crosses 24 of them in depth, so a pixel would have to merge two dozen lists to find the
cones along its ray; a screen tile's list is the union already.

### The lists hold every beam, and past that the brightest
The lists are one storage buffer: a count for each tile and a run of `capacity` indices each. A
tile's capacity is every beam the frame has (rounded up to a power of two, so the buffer is not
remade for each lamp that comes into view), up to what one storage binding holds for the frame's
tiles, and never more than 4,096:

`beams_per_tile = min(4096, max_storage_buffer_binding_size / 4 / tiles - 1)`

Under the 128 MiB binding the renderer asks for on an RTX 4070 (Vulkan and D3D12 alike), that is
all 4,096 at 1600 x 900 (1,450 tiles) and at 3840 x 2160 (8,160 tiles); it first falls short at
8,192 tiles, and is 1,034 at 7680 x 4320. So on this GPU no list is ever full and the order never
drops anything; it is there for a device with smaller bindings, or an 8K frame.

The frame's order is the order a full list keeps: a light the viewer carries (within 2 m of the
camera — a flashlight, a headlamp) first, then brightness at the camera, highest first:

`I × cone(camera)² × window / d² + I × σ × Ω × R / (d_near + 1)²`

— the lamp seen down its own cone, plus what its shaft can scatter: intensity `I` (candela times
the colour's luminance), the fog `σ` along it, the cone's solid angle `Ω` and its range `R`, over
the square of the distance to the nearest of its sphere. Ties go to the lower light index. A
lighthouse's 110-million-candela beam leads everything but the flashlight from anywhere on its
map; a lamp ten times brighter but three times as far off comes after a near one, because what
the camera sees of a shaft falls with the square of its distance.

### Sixteen samples a beam, shared past eight
A beam takes sixteen equiangular samples along each ray that crosses it (ADR 0054). A pixel first
counts the beams of its tile its ray actually crosses (the range sphere and the cone quadric,
which cost little next to a sample); up to eight, each takes sixteen, exactly as before, and past
eight they share the 128 samples eight beams took, never fewer than four each. Each shaft is
noisier where forty overlap; the temporal filter averages successive frames' offsets as it did.
The count is a function of the ray alone, so a frame repeats.

### A shaft fades in near its lamp, and a light can turn its own down
Shaft Nine's dressed tunnels showed the other side of a shaft drawn per pixel: the player's
flashlight, at the chest, filled the lower middle of every frame with a white cone brighter than
anything it lit. The equiangular integral takes the light as a point, whose inverse square has
no bound at the lamp, and a torch's first metres of fog are what the eye looks out through. Two
changes:
- **A fade near the lamp.** Each sample is weighted by `smoothstep(0, fade, distance to the
  lamp)`, with `fade` four of the lamp's `radius` (within a few radii a real lens lights the air
  less than a point would) and two metres for a light the viewer carries. A street lamp with a
  25 cm head fades over its first metre, the lighthouse over two; a lamp with no radius not at
  all.
- **`SpotLight::volumetric`** (the scene's `volumetric`, the inspector's *Fog intensity*,
  reflected for `set_field`), a multiplier on the shaft alone, 1 by default so no light changes.
  At 0 the light draws no beam. The order a full list keeps scales with it. Fogbound's flashlight
  sets 0.5, thinned further by the weather's fog as its whole light used to be, and now lights
  what it points at at full strength in a fog wave.

### The blob: a lamp's toon highlight is its bulb's
The blob had nothing to do with the fog. It is on the wet road (the fog bank preset's wetness
0.35) with or without fog and is gone on a dry one: toon shading ([ADR 0053](0053-toon-shading-and-outlines.md))
gave every light the one painted highlight it gives the sun — a disc where the half vector is
within `specular_size × (1 + roughness)` of the normal, about fifteen degrees across in
reflection whatever lights it. Under a lamp 4.6 m up that is a disc a metre wide on the road,
brighter than the pool round it and the same for every lamp. A lamp's highlight on a toon surface
is now the physical sphere-light lobe (Karis' representative point, the lobe widened by the bulb),
still stepped by its shadow like the bands: the reflection of the bulb, as big as the bulb, spread
by the surface's roughness. The sun and the other directional lights keep the painted disc.

### The blotches: the aerial perspective stops at the scene, not the planet
The floors' blotches were the aerial-perspective table, not their shading. A scene that leaves
`altitude_km` at zero puts the camera on the planet's surface, so a ray below the horizon meets the
planet at a distance that is zero give or take the rounding in `distance_to_ground` — a few metres
either way, differently in each texel. The table stopped such a ray there and added the planet's
sunlit ground (its albedo, the sun, the transmittance), so every floor seen from above took the
sunlit planet in half the table's texels and nothing in the others: squares a table texel across,
invisible on a floor in the sun and plain on a dark one (under a roof, down Shaft Nine). The table
is the air in front of the scene's surfaces, and the scene's surfaces are what a ray ends on:
`fs_aerial` now marches to the slice's distance through air no thinner than at sea level and adds
no ground. The sky still ends its rays on the ground.

### The map cards
`ui_art.py` placed the glow sprites at the old lantern (3.6 m, on the post). They are at the lens
now — 0.8 m out along the arm and 4.64 m up — and the map cards were rendered again with the
current `lamp_post` and its lens, the posts on Main Street turned to reach over the road.

## Consequences
- Lighthouse Point's four headland posts are spot lights like the other six (made so through the
  editor's MCP), and the flashlight and the beam are drawn with all ten.
- **Cost**, RTX 4070 at 1600 x 900, fog bank, GPU time per frame (medians of three runs of 240
  frames; `docs/perf.md` has the method):

  | Scene | Beams before | Beams after | Frame before | Frame after |
  |---|---:|---:|---:|---:|
  | Lighthouse Point, headland, ten spot lamps, flashlight, lighthouse beam | 0.48 ms | 0.46 ms | 3.12 ms | 3.11 ms |
  | Lighthouse Point, beside a headland lamp | 0.99 ms | 0.95 ms | 3.92 ms | 3.93 ms |
  | Main Street, 64 spot lamps in the fog | 3.14 ms | 3.46 ms | 9.10 ms | 9.49 ms |
  | Main Street, 256 spot lamps in the fog | 4.07 ms | 5.72 ms | 11.25 ms | 12.89 ms |

  "Before" drew eight shafts and pushed the rest through the froxels, whose pass was 0.41 and
  0.72 ms in the two dense scenes and is 0.37 and 0.53 ms now it has no spot lights to walk.
  Lighthouse Point costs what it did. The dense grids cost more because every shaft is now a
  shaft: in the 256-lamp view a pixel looks through forty or more cones.
- **Determinism** holds: the lists are an ordered prefix sum and an atomic maximum, the sample
  count is the ray's, and the order is a total order on the frame. `tests/fog.rs` runs a hundred
  swinging beams twice and compares the bytes; the seasons row and the history clamp are
  untouched (the clamp is in `cs_resolve`, which this does not change).
- **Downlevel** is unchanged: it has no froxels and no beams, and its fog is analytic height fog
  in which a lamp lights no cone. The new passes are the Full tier's.
- The beams' two storage buffers bring the beams pass to six storage buffers a fragment stage, of
  the eight the Full tier requires.
- In Shaft Nine's tunnels the flashlight's beam is a soft cone and the tunnel reads in it. A
  scene that saves a spot light writes `volumetric` only where it is not 1.
- A lamp's highlight in toon shading follows its bulb's `radius`; a lamp with no radius has a
  point's highlight, which on a matte surface is next to nothing.
- Every scene with an atmosphere and a camera looking down renders differently where the table
  had the ground in it, which was every floor; the difference is the blotches going.
- Still open: a frame with thousands of spot lights crowded into one view pays for each shaft a
  pixel crosses, at four samples at least; nothing here spends less on a shaft a pixel barely
  sees. And the ADR 0054 caveats stand: a shaft is added over glass and particles in front of it.

## Alternatives considered
- **Raising the cap to 4,096 and walking every beam in every pixel.** The simplest change, and a
  cost that grows with the lamps in the level rather than the ones a pixel sees.
- **The clustered grid's lists.** Twenty-four lists a ray to merge (above).
- **A froxel tier for distant spot lights.** The froxels' staircase is worst on a narrow distant
  cone, which is exactly the lighthouse; and the bins already make a distant beam cheap, since it
  covers few tiles.
- **Fewer samples for dim or distant beams.** A threshold on brightness needs an exposure the fog
  does not know; the shared budget spends less only where many shafts overlap, which is where it
  is spent.
