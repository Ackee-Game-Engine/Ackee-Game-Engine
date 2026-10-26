# The night market's art

Phase 71e rebuilds the night market -- Phase 7's lights sample and Phase 16's reflections
measurement, `samples/lights_*` -- with authored art, made the way the villa's is
(`tools/blender_art/villa/README.md`): by scripts, deterministically, with fixed seeds and nothing
downloaded. The scene is laid out as it was by `samples/lights_assets/tools/generate_market.py`:
two rows of ten stalls, 480 lanterns on 24 strings across the aisle, a lamp under each awning
(500 point and spot lights, each with its `Flicker`), the baked probe volume and Phase 67's crowd
of 5,000; what changed is what they are made of.

## Pinned versions

The villa's: Blender **5.2.2 LTS** (hash `d13f752e3b9c`) at `G:\Blender\blender.exe` on the
reference machine, Python 3.12.10, NumPy 2.5.3 and Pillow 12.3.0.

## Making it all again

```bash
# The textures, into samples/lights_assets/textures (about 10 s).
python tools/blender_art/market/textures.py

# The models, into tools/blender_art/market/export (a few seconds; the folder is not committed).
G:/Blender/blender.exe --background --factory-startup \
    --python tools/blender_art/market/build.py -- --out tools/blender_art/market/export

# Through the engine's import pipeline into samples/lights_assets/models.
bash tools/blender_art/market/import.sh

# The scene, then the probe volume baked again for the new geometry.
python samples/lights_assets/tools/generate_market.py
target/debug/ackee bake samples/lights_rust
```

| Script | |
|---|---|
| `models.py` | The stall (its timber frame, the awning, crates, produce and a charcoal grill, one model per material), the paper lantern, the stall lamp, the signboard, the cables and festoon bulbs, and the cobbled square. |
| `build.py` | Runs the above in Blender and exports one `.glb` per model, with `counts.json`. |
| `textures.py` | Every texture: cobbles, stained timber, pine, striped canvas in three colourways, the produce atlas, the lanterns' paper and what of it glows, the lamps' and grills' atlas, and the six signs. |
| `import.sh` | `ackee import` for every model, with the preset each takes. |

The builders are the villa's `lib.py` and the noise helpers its `textures.py`'s.

## What is where

- **The stalls** are a timber frame with a back of boards and two shelves, a counter, rafters, a
  striped canvas awning with a scalloped valance (red, teal or gold: one mesh, three material
  files), crates stacked at the ends and on the counter, heaps of produce, and a charcoal grill at
  the counter's end where Phase 41's smoke and embers rise. Nothing solid at a shopper's height
  leaves the footprint the crowd keeps out of.
- **The lanterns** are ribbed paper between lacquered caps, the paper glowing through an emissive
  map (brighter between the ribs) in the lantern's colour; each still has its point light and its
  `Flicker`. They hang from 24 strings across the aisle, tied to a cable along each row of stalls
  over masts behind the counters, with small festoon bulbs along the cables that glow and light
  nothing.
- **The stall lamps** are enamelled shades with a glowing bulb, each still a shadowed spot light.
- **The signs** are six boards painted for the sample, as pictures (noodles, a fish, tea, fruit,
  lanterns, spices) so there is no typeface to license and no lettering to translate.
- **The street** is granite setts, the joints damp.

## Budgets

| | Budget | Built |
|---|---|---|
| Source triangles, all models | 40 k | **19.9 k** (11 models; `counts.json`) |
| — the lantern, placed 480 times | 600 | 520, with generated levels of 260 and 130 |
| — a stall, all its parts | 6 k | 4.6 k (frame 276, awning 348, crates 1.4 k, produce 2.4 k, grill 216) |
| Texture memory, loose files (RGBA8 with mips) | 48 MiB | **39.7 MiB**; cooked uncompressed, for parity |
| Committed binaries the phase added to `samples/lights_assets` | 15 MiB | **8.6 MiB** (models 0.9, textures 7.7) |
