# ADR 0046: Rain is a lattice, the ground's state is the CPU's, and the GPU only ever sees a picture of it

- **Status:** Accepted
- **Date:** 2026-09-22

## Context
[ADR 0045](0045-weather-simulation-and-replication.md) is the state: one small deterministic thing
on the fixed step that says it is raining. This record is what that costs to *see* — the drops in
the air, the ground they land on, and the cloud deck over both.

Three problems, and they are not the same problem.

**Rain in the air** is the classic case where the obvious design is wrong. A swarm — spawn a
particle at the top of a box, integrate it down, respawn it when it leaves — needs per-drop state,
needs respawning when the camera moves, drifts under floating-point integration, and cannot be
replayed without carrying the whole buffer in the save. A player walks a kilometre in a storm and
every drop has to be somewhere sensible the whole way.

**Wetness on the ground** is not a global. A global `wetness` says the yard is soaked; it cannot
say the barn floor is dry, and the barn floor being dry is the entire point of a roof. Whatever
answers that has to know what the sky can see from each square metre of ground — which is a
question about the static world that nothing in a frame can answer, because a roof is geometry the
terrain knows nothing about and the runtime map around the camera only reaches as far as the
camera.

**Both** land on a renderer that has been at the Downlevel tier's limit since Phase 19: **sixteen
sampled textures in a fragment stage**, counted by `crates/ackee_render/tests/binding_budget.rs`
without a device so that the next feature has to choose rather than discover
([ADR 0015](0015-render-graph-and-tiers.md), and the Phase 19 record at
[ADR 0040](0040-atmosphere-and-volumetrics.md)). Wet pavements, puddles and snow want a texture,
and there was not one.

## Decision

### Precipitation is a closed-form lattice, not a swarm
`PrecipitationKind::extent` metres of world space (40 × 30 × 40 for rain, 24 × 18 × 24 for snow)
are tiled in all three axes with **one drop per cell**, and a frame draws the tile the camera is
standing in. A drop's place is a closed form of its index, the field's seed and the clock:

- nothing is ever spawned, so nothing has to be respawned when the camera moves, and a thousand
  metres of travel leaves every drop inside the box by construction;
- the same tick places every drop where it placed it last time, so a frame drawn twice is the same
  frame twice and a replay is the storm it recorded;
- the drop buffer is **derived state**. Nothing reads it back into the simulation, which is why
  there is no per-frame integration to drift.

The clock reaches the GPU already wrapped into one box with the whole boxes that have gone by
carried beside it as an integer, because an hour of rain is 32 km of fall and an `f32` cannot hold
that to the millimetre. Wrapped, it never has to.

`Renderer::set_precipitation(None)` — or an intensity of zero — is the feature off entirely: no
passes, no buffers touched, no bindings bound, and a byte-identical frame.

### Collision is two tests, and the roof is the same texel as the ground
The **rain occlusion map** is a square of orthographic depth looking straight down at 64 m of world
around the camera, drawn from **static geometry** by the shadow pipelines every eight frames (or at
once when the camera leaves its 8 m snapping cell, so the map does not swim). It gives the height
of the topmost static surface under any point in the box in one texel fetch, whether or not the
camera is looking that way.

That single fetch is both answers at once, and this is the reason the map is shaped the way it is:
it is the ground outside the view, *and* it is the roof — a roof **is** the topmost surface over
the floor beneath it — so a drop stops on the roof and the floor stays dry without anything
modelling "indoors". It also carries the **terrain**, which the roadmap did not ask for and which
turns out to be what makes it usable on a streamed heightfield: the terrain's tiles are on the GPU
and drawing them into the map is free beside reading their heights back.

The second test is the pre-pass scene depth, which is the only one that knows about anything that
moves.

A drop that crosses a surface writes a hit — where it landed, the surface's up, its age and which
of the two it was — into slot
`index % SPLASH_SLOTS` (4,096) of a **hit buffer**. The splashes come off that buffer through an
indirect draw, and `Renderer::precipitation_hits()` reads the same records back for tools and
tests. The hit buffer is deliberately *not* what the puddles ripple from: it is a Full-tier storage
buffer, and binding it to the forward pass would cost the Downlevel tier a slot it has not got.
Rings hashed from a metre lattice at the rain's own rate look the same and cost nothing.

**Per tier.** Full: 100,000 drops or 50,000 flakes stepped in compute, stretched along the
velocity, lit by the sun and the sky, both collision tests, splashes and the hit buffer, a 512²
occlusion map read on the GPU. Downlevel: 4,000 drops placed on the **CPU by the same closed form**
and drawn down the tier's own particle path as soft dots, no stretching, no scene-depth collision,
no splashes and no hit buffer, under a 256² map read back asynchronously — because being kept out
from under a roof is the one part of the effect a player would notice missing.

### The surface state lives on the CPU; the GPU gets a picture
`ackee_engine::surface::SurfaceGrid` is the **authority**: 256 × 256 cells of 2 m — 512 m around
the active camera — advanced one fixed tick at a time, shifted by whole cells so the overlap keeps
its state and only the newly entered strip is seeded, from the weather's own globals so the edge
of the window agrees with the global parameter rather than stepping at it. Flat `Vec<f32>`, fixed
loop order, no hash map and no clock, so `SurfaceGrid::hash` goes in the report beside the
weather's and two runs on any number of threads agree.

Three inputs decide a cell: the **baked sky exposure** under it, the ground's **slope**, and the
weather. Wetness approaches a target (`dw = (1−w)·wet − w·dry`) rather than climbing linearly,
which is why rain cannot push it past one; drying is faster when it is warm and windy and a
quarter as fast in shade, because a floor under a roof that somehow got wet stays wet far longer
than the yard. Snow gathers below 0 °C where the slope allows and melts above it; tracks are
pressed in and refilled by snowfall. The window is re-read from the terrain a band of rows at a
time (`REFRESH_BANDS`, sixteen ticks to a sweep) so a tick costs one band of queries rather than
65,536 — except on the first step, which reads the whole window, because a grid whose first eight
ticks thought the barn floor was open sky would have wet it before it found out.

`SurfaceGrid::pack` renders the window into one `Rgba8` image — R wetness, G snow over
`MAX_SNOW_DEPTH`, B track depression, A the baked puddle mask — plus a second plane of the baked
exposure for the debug view. **Nothing is read back.** Every number in the picture was decided on
the CPU.

That direction is the whole point. Everything that has to be deterministic, replicated, saved,
hashed and queryable from gameplay (`wetness_at`, `snow_depth_at`, `track_at`) is on the CPU;
everything on the GPU is a view of it. A grid that lived in a storage texture would be a grid that
could not go in a report.

### The texture is 256², and the detail is made in the shader
`SURFACE_RESOLUTION` is 256 — one texel per grid cell, two metres each. A finer texture would carry
several copies of every cell and nothing else, so the detail that keeps a wet edge from reading as
2 m blocks is **noise in the shader** (`common/surface_state.wgsl`): value noise from an integer
lattice hash, one octave at about three metres on every tier and a second at two thirds of a metre
on Full, used by `surface_shape` to ravel the *middle* of a value while leaving zero dry and one
covered.

Two `Rgba8Unorm` layers — the state, and the baked exposure for `DebugView::SkyExposure` — half a
megabyte in all, allocated once and zero until a scene feeds it. Zero is dry, bare, untrodden
ground with no puddle in it, and the window width in the frame uniform is zero as well, which is
what every shader tests before it reads a texel.

The resolution is **fixed across tiers**, because the terrain's bind group points at this texture
and a tier switch must not reallocate what it points at. The tier difference is in how it is
*read*: Downlevel snaps the lookup to `DOWNLEVEL_SURFACE_STEP` texels (4 m, which is the resolution
its occlusion map works at anyway) and takes one octave of noise. Outside the window both tiers
clamp to the edge texel, exactly as `SurfaceGrid::wetness_at` does on the CPU, because a hard cut
at 256 m would be a ring of dry ground around the player.

### The sixteenth texture was bought, not borrowed
The Downlevel forward pass was at nine sampled textures in the frame group and seven in the
material group — exactly sixteen — so the surface state had nowhere to go. One was **freed in the
same commit that spent it**, which is what that budget test is for.

The Downlevel cluster lists were two integer textures: one of offsets and counts, one of light
indices. A cluster's offset is its index times a fixed stride and needed no table at all, and its
count now rides in the high sixteen bits of the first slot of its run (`common/lighting.wgsl`). The
two became one, and the freed slot is the surface state — which is why this tier draws the same wet
pavements, puddles and snow the Full one does rather than losing the feature to a budget. The
totals are unchanged, and the test still asserts them.

The terrain reads the state from its **own** bind group, not the forward pass's, which is how the
terrain's *vertex* stage can lower the ground where a footprint lies without spending a
fragment-stage slot.

### The shading, as the shader documents it
`weather_surface` takes a surface's world position, its **geometry** normal (before any map — the
snow lies on what faces up, and a normal map must not be able to say a wall faces the sky), its
shaded normal, albedo, roughness, metallic, the view and light vectors, and the material's
`porosity`, and returns what the weather made of it. A negative porosity is a material that opted
out (`weather: false`).

- **Wet** is `surface_shape(wetness, noise)` scaled by how far up the surface faces. A film of
  water fills the pores, so albedo is multiplied by `mix(1, 1 − 0.5·porosity, wet)` — the darkening
  every wet pavement has — roughness goes towards `min(roughness, 0.1)`, the normal is flattened
  35 % of the way towards the geometry normal (a film flattens the grain it fills), and the caller
  mixes its F0 towards `WATER_F0` = 0.02 by `wet · (1 − metallic)`: a metal under a film still
  reflects as a metal where the film is not.
- **Standing water** is the cooked puddle mask against a level that rises with the wetness —
  `smoothstep(1 − wetness, 1, puddle)`, gated to ground that faces up — so a shower wets the
  ground and a downpour fills it. Water is albedo × 0.25, roughness 0.02, metallic 0, F0 = water's,
  and a normal tilted by `puddle_slope`: two waves scrolling along the wind at a strength that
  never quite reaches zero (or a puddle under a roof is a mirror), plus, on Full, the rain's rings
  — one drop per metre cell, phase hashed from the cell, expanding and fading, the neighbourhood of
  nine covering every ring that can still reach the pixel.
- **Snow** goes over both, because it is what is on top: `surface_shape(snow, noise)` × how far up
  the surface faces × `(1 − 0.35·track)`, mixing albedo to `(0.85, 0.86, 0.88)` and roughness to
  0.6, rounding the normal 70 % towards straight up (snow takes the shape of a drift rather than
  of the thing it is on) and then tilting it by the **gradient of the track depression**, which is
  what gives a footprint an edge on a mesh where there is no vertex to lower. Snow's own light is a
  wrap term, `(dot(n,l) + 0.5) / 1.5`, because snow is a slab of ice crystals and not a painted
  surface; without it a snowfield reads as white plastic. On Full it also sparkles: a facet per
  couple of centimetres on a world lattice, five in a hundred of them tilted and lit as mirrors, so
  it does not crawl with the camera. Downlevel snow is white and matte, which is the one thing it
  loses.

`surface_depression = track · snow · MAX_SNOW_DEPTH` is the metres the terrain's vertex stage
lowers by, and the gradient the fragment stages tilt by, so a footprint in the ground and a
footprint on a mesh are the same number read two ways.

### The sky-exposure map is cooked, and it is two questions in one file
`<terrain>.expo` (`ACKEXPO`) is baked by `ackee cook` with `ackee_bake`'s BVH: two bytes a cell on
a one-metre grid (two metres over 4 km of terrain, recorded in the header so a reader never
guesses).

**Exposure** is 32 cosine-weighted rays from 0.3 m above the ground — cosine-weighted because rain
and light both arrive mostly from overhead, and a ray grazing the horizon says much less about a
cell than one straight above it — traced against the scene's static meshes, *exactly as the light
bake gathers them*, plus a coarse mesh of the terrain itself so a cliff shades the valley under it.
The coarse terrain goes in at about 4 m spacing because sky visibility is low-frequency and a
2 km terrain at its own resolution would be eight million triangles; each coarse vertex takes the
**lowest** of the fine heights around it, because a coarse ground that sat above the fine one would
shadow every cell with itself. The directions are a Hammersley set rotated by a per-cell SplitMix64
offset, so the bake is the same on one thread or twenty and on two runs.

**Puddles** need no rays at all: a cell holds water where it is flat *and* lies at least a margin
below the **mean** of the ground on a ring a few cells out. The mean rather than the minimum, on
purpose — in a smooth bowl only the single lowest cell is below *every* point of its ring, which
would make every puddle one cell wide. The mean is the discrete Laplacian, so a ramp and a ridge
both answer no and only a dish answers yes. Blurred once, so a puddle's edge is not a cell's edge.

The cook writes the map into the pack **and** beside the manifest, so a loose run and a packaged
run read the same bytes, and caches it by content hash. A terrain with no map is simply out in the
open everywhere: nothing fails.

### Friction moves through colliders; tile data is never touched
`Physics::set_friction(entity, friction)` sets every collider an entity owns, terrain tiles
included, and `set_terrain_tile_friction` does one tile. The weather lowers a tile's grip by the
mean wetness over it — `dry × (1 − WET_FRICTION_LOSS · wetness)`, half at soaked, because water on
soil is slippery and not frictionless and a number that took a surface to zero would make a wet
hillside a slide — and rewrites it only when it has moved by `FRICTION_STEP`, so a drizzle does not
touch every collider in the world sixty times a second.

**Nothing writes tile data, ever.** That is the terrain hash rule
([ADR 0028](0028-terrain.md)): a terrain's manifest hash is what the join handshake refuses a
mismatched client on, and a storm that changed the ground would make every client's terrain differ
from the server's within a minute of rain. Wetness reaches physics through the collider's material
and reaches the shader through a texture; the tiles are read-only in both directions.

<!-- 21h clouds: filled in when built -->
### Clouds (intent, not yet built)
Milestone 21h is not in the tree at the time of writing. What is planned, as the roadmap states
it, and what this record commits to when it lands:

A `volumetric_clouds` entity section on the Full tier. A **weather map** — coverage, type and
precipitation taken from the `Weather` state and scrolled by the wind — over 3D shape and detail
noise (Perlin–Worley, generated deterministically at startup or cooked as `ACKVOL`), ray-marched at
quarter resolution with temporal reprojection and seeded offsets, lit by the sun with a
multiple-scattering approximation and ambient from the sky-view table, and taking the lightning
flash that `Weather::flash()` already publishes for exactly this. A **cloud shadow map** — the
projected coverage — dims the sun in shading and in the volumetrics; the clouds occlude the sun
disc and feed the sky-view table so the image-based lighting follows. Downlevel draws a 2D cloud
layer from the same weather map and the same noise under the same shadow map. Debug view
`CloudShadow`.

The rules it inherits from the two halves that *are* built: coverage zero must be byte-identical to
a frame without it, the noise must be a function of a seed rather than of a clock, and whatever the
Downlevel tier gets must come out of the same weather map rather than being a second model that
disagrees with the first.

## Consequences

**Measured, at 1080p on the RTX 4070.** 100,000 drops cost about **0.1 ms** in all — the
simulation, the draw and the amortised occlusion map together — against the 1 ms the roadmap
allows. The breakdown is in the rendering chapter.

**The surface grid is 768 KB of CPU state and half a megabyte of GPU texture**, uploaded every few
frames (`SURFACE_UPLOAD_PERIOD`) and skipped entirely when the grid's own hash has not moved, so a
still scene in settled weather uploads nothing.

**Both tiers draw the same weather on the ground.** Wet surfaces, puddles, snow and tracks are on
Downlevel too, at 4 m lookups with one octave of noise and matte snow, because a slot was bought
for them rather than the feature being cut. The precipitation *in the air* is where the tiers
genuinely differ.

**Two debug views, and they answer different questions.** `SkyExposure` draws what the cook found
over each square metre — black under a solid roof, white under open sky, deep blue outside the
window where nothing is known — which is how a barn missing from the cook is found. `Wetness`
draws the grid's wetness, the water it has filled the hollows to and the snow over both, *with the
same noise the shading uses*, so what is shown is what is shaded. `RainOcclusion` draws the map,
north up and east right.

**A scene with no weather renders byte for byte what it rendered before.** Every function in
`surface_state.wgsl` returns nothing when `frame.surface.w` is zero, and the precipitation passes
are not in the graph.

## Not done

- **21h: volumetric clouds and the cloud shadow map.** See the section above. Until they land,
  `cloud_cover` drives the presets' render profiles and the atmosphere, and nothing draws a cloud.
- **The pre-pass does not know about the weather.** `motion.wgsl` writes the material's own normal
  and roughness rather than the weathered ones, so the screen-space trace aims its rays with the
  dry surface's roughness. A puddle reflects through whichever of the traced reflections, the
  screen-space trace, the probes or the sky the scene has, but the trace was aimed before the
  water was known about.
- **The puddle ripples do not read the hit buffer.** They are rings hashed from a metre lattice at
  the rain's rate, which look the same and cost the Downlevel tier nothing. The real hits are there
  (`precipitation_hits`) for anything that wants them.
- **Nothing accumulates on top of meshes that are not ground.** Snow lies on up-facing surfaces
  through the shader, which is an overlay and not a depth: a windowsill gets white, it does not get
  a drift with a silhouette.
- **The occlusion map is static geometry only.** A door that opens does not let the rain in until
  the next render of the map, which is at most eight frames; anything that moves is handled by the
  scene depth, which only covers what the camera can see.

## Alternatives considered

- **A stepped swarm of particles for rain.** The design every engine starts with. It needs per-drop
  state, a respawn rule, and an integration that drifts; a replay would have to carry the buffer,
  and a camera that moved a kilometre would spend that kilometre respawning. A closed form has no
  state to drift, nothing to respawn and no buffer to carry, and it is the *same* form on both
  tiers, which is what lets the Downlevel path be 4,000 drops of the identical field rather than a
  different effect.
- **A rain occlusion map rendered only from meshes, with the terrain heights read separately.**
  Two lookups and a streamed heightfield that has to be queried from the GPU. The terrain is
  already on the GPU as tiles; drawing it into the map makes one texel fetch the whole answer.
- **Reading the drop or hit buffer back into the simulation.** It would let splashes wet the ground
  where they actually landed. It also makes the ground's state a function of a GPU, which is
  same-machine deterministic at best — and the ground's state is in the report and on the wire.
  The CPU grid decides wetness from exposure and intensity, which two machines agree on.
- **The surface state as a GPU storage texture, advanced in compute.** Faster and finer, and it
  cannot be hashed, saved, replicated, or asked "how wet is it here?" by gameplay. The grid is
  small enough — 65,536 cells — that the CPU is not the problem.
- **A 1024² surface texture,** which is what the roadmap asked for. At a 2 m cell over a 512 m
  window that is sixteen copies of every cell. The detail belongs in the shader's noise, where it
  costs no memory and no upload, and the texture is exactly the grid.
- **Cutting wet surfaces, puddles and snow on Downlevel** rather than finding a binding slot. It
  was the honest option while the budget was full, and it would have made the weather a Full-tier
  feature for the half of it a player looks *at* rather than *through*. Packing the cluster count
  into the light-index run cost a shift and a mask in `lighting.wgsl`.
- **A finer surface cell than 2 m.** A footprint is about the size of a cell already; finer cells
  are four times the state and four times the terrain queries for a wet edge that the shader's
  noise is drawing anyway.
- **Baking the puddle mask from the lowest cell of a ring rather than the mean.** Simpler and it
  makes every puddle one cell wide, because in a smooth bowl only one cell is below all of its
  ring.
- **Tracing sky exposure per frame instead of baking it.** The runtime occlusion map does exactly
  that, and it reaches 64 m around the camera and knows nothing about the valley the player is
  about to walk into. The two are complementary: the baked map is the world, the runtime map is
  the neighbourhood.
- **Making the ground wet by writing the terrain's tiles.** The shortest path from rain to a
  darker hillside, and it changes the terrain's content hash, which is what the join handshake
  refuses a client on. Friction goes through the collider and colour goes through a texture,
  precisely so that the tiles never move.
