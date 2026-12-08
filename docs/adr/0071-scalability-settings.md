# ADR 0071: Scalability settings for graphics presets

- **Status:** Accepted
- **Date:** 2026-10-01

*Update 2026-12-08:* three settings joined the table below: `shadow_filter`, `texture_budget_mb`
([ADR 0068](0068-texture-streaming.md)) and `particle_density`
([ADR 0153](0153-six-things-a-game-asked-for.md)). Meshes nothing draws are freed when a scene
replaces another (2026-10-03), so a lower `mesh_quality` gives its memory back at the next scene
load. The settings are kept in `device_settings.ron`, beside `player_settings.ron`, since
2026-11-27.

## Context
Fogbound's Veilwood (`samples/fogbound_assets/DESIGN.md` §5, *Performance and memory budget*) is
authored for the best machine first: every asset at the quality Ultra draws near the eye, measured on
the user's RTX 4070 at 4K, and then scaled down by the game's graphics presets to the 8 GB cards on
High and Medium and to 4–6 GB cards (an RX 5500 XT 4 GB, an RTX 2060 6 GB) on Low. Until now a game
could scale only what it controls itself -- how near detail groups switch on, the far plane, how many
particles and lights it spawns. What the assets cost in memory and on the GPU was what they cost on
Ultra, and a 4 GB card could not be promised at all.

The preset table names what it needs: the largest size a texture is loaded at, which levels of a
model are resident, a multiplier on every level-of-detail switch distance (Ultra 1.5, Low 0.5), a
share of every foliage layer and a multiplier on its reach, the shadow maps' size and reach and
cascade count, how many local lights a view lists and how many spot lights get a fog shaft. Two
rules came with it: Ultra's assets are never cut to make a number (4K at 60 fps is reached with
DLSS or FSR, native reported beside it), and nothing may need ray tracing.

## Decision

### One settings struct in the renderer, reached by name
`ackee_render::Scalability`, set with `Renderer::set_scalability` and read with
`Renderer::scalability`; gameplay reaches every field by name through the named graphics settings
(`ctx.set_graphics("lod_bias", 1.5)`, `ctx.graphics("lod_bias")`), on both tiers and both APIs, from
Rust and C++, with no ABI change. A value outside a setting's range is refused (`set_graphics`
returns false) rather than clamped, so a menu learns it asked for something that is not there.
**Every default is what the renderer did before**, so a game that never touches them draws what it
drew, byte for byte:

| Name | Default | What it does | When |
|---|---|---|---|
| `texture_quality` | 0 | the largest a material texture is uploaded at: 0 as authored, 1 2048, 2 1024, 3 512; a cooked texture drops its top mip levels, an image is halved until it fits; sprites and UI are left alone | at the next scene load |
| `mesh_quality` | 0 | 0 every level resident; 1 a model whose finest level is over 100,000 triangles loads from its second level; 2 every model with levels does | at the next scene load |
| `lod_bias` | 1 | a multiplier on every mesh's and foliage layer's switch distances: above 1 keeps the finer levels further out | every frame |
| `foliage_density` | 1 | the share of every foliage layer's instances drawn, chosen by a stable hash of where each stands (a thinner setting keeps a subset of a thicker one) | every frame |
| `foliage_distance` | 1 | a multiplier on every foliage layer's cull distance | every frame |
| `shadow_resolution` | 0 | the cascades' and shadowed lights' map size, 256–4096; 0 is the scene's own | at once |
| `shadow_distance` | 0 | the cascades' reach in metres; 0 is the scene's own | at once |
| `shadow_cascades` | 0 | how many cascades, 1–4; 0 is the scene's own | at once |
| `light_budget` | the tier's | the most local lights a view lists, nearest first, after the frustum; never more than the tier's own (4,096 Full, 170 Downlevel) | every frame |
| `fog_beams` | 4,096 | the most spot lights given a fog shaft, the camera's own lamp first, then the brightest at the camera | every frame |

A preset that depends on the card -- the Veilwood's Low takes textures to 512 on a card under
5 GB -- reads **`vram_gb`**, read-only: the GPU's own memory in GiB, DXGI's dedicated video memory
on D3D12 and the largest device-local heap on Vulkan (0 where the driver was not asked: not
Windows, or GL). The RTX 4070 reads 11.7 on both.

The shadow overrides lie *over* the scene's settings rather than replacing them: the scene and its
render volumes go on setting their own (`Renderer::shadow_settings` reads those), and what is drawn
is theirs under the overrides (`Renderer::effective_shadow_settings`); setting an override back to
0 gives the scene's back.

### What loads, decided where it loads
`texture_quality` caps the size in the renderer's upload of a mipmapped texture, beside the device's
own size limit, which already dropped the top levels of a cooked texture that does not fit.
`mesh_quality` is the engine's to decide, because it decides what is uploaded at all: as a model
with levels is loaded, the engine reads its settings and, where the quality says so, loads the
second level as the entity's own mesh and keeps the levels after it. The finest level is then never
uploaded.

Both take hold **at the next scene load**, which is where a game's preset is promised to apply. As a
scene starts loading, the engine compares the qualities its asset cache was filled under with the
renderer's: textures loaded under another `texture_quality` are let go (and freed where no live
material names them), and meshes loaded under another `mesh_quality` are forgotten, so the scene
uploads afresh. Meshes are not freed, because the cache never frees a mesh; a game that lowers its
preset mid-session gets the memory back at its next start.

So that a 4 GB card's Low is in force from the first frame, a setting made by name is also kept in
the player's settings (`scalability.<name>` in `player_settings.ron`, beside the backend choice), and
the engine gives those to the renderer before the first scene loads anything.

### The rest, read every frame
`lod_bias` multiplies the measured screen size a mesh's levels are chosen by (the switch distances
times the bias said the other way round) for static and skinned meshes, and the foliage layers' own
switch distances. `foliage_density` filters a layer's candidates on the CPU before the cull (both
tiers cull what is left as before), and its shadow casters the same way. `light_budget` lowers the
tier's own budget in the light list, which already kept the nearest. `fog_beams` truncates the
shafts' list, which is already sorted with the camera's own lamp first and then by brightness at the
camera.

## Consequences
- The presets of the Veilwood's table are each a handful of `set_graphics` calls; Fogbound's other
  maps gain the same scaling.
- `mesh_quality` and `texture_quality` cost a scene load to change, and lowering `mesh_quality` frees
  no mesh memory until a restart. A texture is the larger share of the memory on every preset.
- A model loaded from its second level draws that level near the eye: the point of Low. Its
  collision and its gameplay are the scene's, unchanged.
- Tests: `crates/ackee_render/tests/scalability.rs` (the defaults change nothing and coming back to
  them is exact; the bias moves the switch; density and distance thin the meadow; the light budget;
  the shafts; the texture cap, cooked and raw, and a sprite left alone), the settings' own unit
  tests, `crates/ackee_engine/tests/scalability.rs` (what a scene load uploads under each quality, a
  light model left whole at quality 1, the player's settings in force before the first load) and
  the named settings' test in `ackee_script_host`.
