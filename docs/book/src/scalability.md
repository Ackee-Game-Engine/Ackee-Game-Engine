# Graphics presets: the scalability settings

A game made for the best machine has to run on the others too. Author every asset for the top
preset — its textures at full size, its levels of detail as fine as Ultra wants near the eye —
and let the presets turn down what is drawn and what is loaded. The engine's part of that is a
set of **scalability settings**, by name, on both tiers and every graphics API
([ADR 0071](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0071-scalability-settings.md)).

```rust
// Low, for a 4 GB card.
ctx.set_graphics("texture_quality", 2.0); // textures at most 1024
ctx.set_graphics("mesh_quality", 2.0);    // models from their second level
ctx.set_graphics("lod_bias", 0.5);        // coarser levels at half the distance
ctx.set_graphics("foliage_density", 0.4);
ctx.set_graphics("foliage_distance", 0.55);
ctx.set_graphics("shadow_resolution", 1024.0);
ctx.set_graphics("shadow_distance", 50.0);
ctx.set_graphics("shadow_cascades", 2.0);
ctx.set_graphics("light_budget", 48.0);
ctx.set_graphics("fog_beams", 1.0);
```

```cpp
set_graphics("lod_bias", 1.5f); // Ultra keeps the fine levels half as far again
const float bias = graphics("lod_bias");
```

| Setting | Default | What it does | Takes hold |
|---|---|---|---|
| `texture_quality` | 0 | the largest size a material texture is loaded at: 0 as authored, 1 2048, 2 1024, 3 512 | next scene load |
| `mesh_quality` | 0 | 0 every level of a model resident; 1 models whose finest level is over 100,000 triangles load from their second; 2 every model with levels does | next scene load |
| `lod_bias` | 1 | a multiplier on every model's and foliage layer's level switch distances; above 1 keeps detail further out | next frame |
| `foliage_density` | 1 | the share of every foliage layer drawn, 0 to 1, by a stable hash of where each instance stands | next frame |
| `foliage_distance` | 1 | a multiplier on every foliage layer's cull distance | next frame |
| `terrain_detail` | 3 | how many of its finest nodes (32 cells) away a terrain is drawn in its finest level, 2 to 16, each coarser level reaching twice as far as the last: on 4 m cells, 3 draws 32 m ones past 1.5 km and 6 past 3 km. A run can be handed it too: `ACKEE_GRAPHICS=terrain_detail=6` | next frame |
| `shadow_resolution` | 0 | the shadow maps' size, 256 to 4096; 0 keeps the scene's | at once |
| `shadow_distance` | 0 | how far the cascades reach, metres; 0 keeps the scene's | at once |
| `shadow_cascades` | 0 | how many cascades, 1 to 4; 0 keeps the scene's | at once |
| `light_budget` | the tier's | the most local lights a view lists, nearest first (4,096 on the Full tier, 170 on Downlevel at most) | next frame |
| `fog_beams` | 4096 | the most spot lights given a shaft through the fog, the camera's own lamp first | next frame |
| `shadow_filter` | 0 | how the main light's shadow is filtered: 0 the scene's own, 1 no soft shadows, 2 no contact shadows either | at once |
| `particle_density` | 1 | the share of every emitter's live particles drawn, 0 to 1, by a stable hash of each particle's number, so one is drawn for its whole life or not at all ([Particles](particles.md#fewer-particles-on-a-slower-card)) | next frame |
| `texture_budget_mb` | 0 | the video memory streamed material textures may take, in MiB; 0 streams nothing ([Texture streaming](texture-streaming.md)) | on or off: next scene load; a new budget: next frame |

`vram_gb` is read-only: the GPU's own memory in GiB (0 where the engine could not ask the driver),
for a game that picks its preset, or its texture size, by the card. So are `texture_resident_mb`
(what streamed textures take now) and `texture_streaming_active`.

Every default is what the renderer did before the settings existed, so a game that never sets
them draws exactly what it drew. A value a setting cannot take is refused — `set_graphics`
returns false and nothing changes — so a menu can tell. Reading a setting gives back what was set;
`light_budget` reads what the tier allows of it.

**At the next scene load.** `texture_quality` and `mesh_quality` decide what is uploaded, so they
apply to the next scene that loads: it lets go of textures loaded at the old size (freeing those
nothing uses any more) and loads its models from the levels the new quality keeps. Meshes
nothing draws any more are freed then too, so lower the preset before loading a level rather than
in the middle of one.

**Remembered.** A setting made by name is also kept in the player's settings (as
`scalability.<name>`, in `device_settings.ron` beside `player_settings.ron`: they are this
machine's, and a cloud save does not carry them), and the engine applies those before the first
scene of the next run loads anything — so a 4 GB card starts on Low from the title screen, not
after it. A game that keeps its own options file can go on doing so; the two agree.

**The shadow settings** lie over the scene's own `shadows` and its render volumes' rather than
replacing them: set `shadow_distance` back to 0 and the scene's distance is back.

**On a phone or a tablet** the engine starts from a preset of its own, Mobile Low, Mid or High,
chosen by the device: it sets every one of these, and the player's remembered settings and the
game's `set_graphics` come after it ([Presets, heat and battery](mobile.md#presets-heat-and-battery)).

## What a preset does not need

Nothing here turns on or needs ray tracing, and nothing changes a game's simulation, collisions
or navigation: the settings are about pictures and memory. `particle_density` is no exception:
every particle is still simulated, so a replay, a report and what gameplay reads of an emitter
(`particle_count`) are the same at every density; only the share drawn changes. Ultra's assets are the assets as
authored — no setting raises a texture above its file or a level above the model — and Ultra at
4K is reached at 60 frames a second with an upscaler ([Upscaling](upscaling.md)) rather than by
cutting the assets.

## Tests

`crates/ackee_render/tests/scalability.rs` (each setting doing what it says, and the defaults —
including coming back to them — changing nothing byte for byte, on both tiers) and
`crates/ackee_engine/tests/scalability.rs` (what a scene load uploads under each quality, and the
player's settings in force before the first load).
