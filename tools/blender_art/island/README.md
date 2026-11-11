# The island's art

Phase 71d dresses the island -- Phase 12's terrain sample, `samples/terrain_*` -- with authored
art, made the way the villa's is (`tools/blender_art/villa/README.md`): by scripts,
deterministically, with fixed seeds and nothing downloaded. The terrain itself is unchanged: the
same 2 × 2 km of 8 × 8 tiles, the same heights, splat weights, grass density and painted palms,
written by `make_terrain_assets`; what changed is what stands on it and what its layers wear.

## Pinned versions

The villa's: Blender **5.2.2 LTS** (hash `d13f752e3b9c`) at `G:\Blender\blender.exe` on the
reference machine, Python 3.12.10, NumPy 2.5.3 and Pillow 12.3.0. A model exported by another
Blender is the same model and a different file, and `ackee import` would say its source changed.

## Making it all again

```bash
# The textures (into samples/terrain_assets/textures) and the foliage atlases the plants embed
# (into tools/blender_art/island/export/atlas), about 15 s.
python tools/blender_art/island/textures.py

# The models, into tools/blender_art/island/export (about 10 s; the folder is not committed).
G:/Blender/blender.exe --background --factory-startup \
    --python tools/blender_art/island/build.py -- --out tools/blender_art/island/export

# Through the engine's import pipeline into samples/terrain_assets/models, recording each
# model's settings beside it.
bash tools/blender_art/island/import.sh

# Stand the dressing on the ground: rewrites the "Dressing" section of the island's level.ron.
python tools/blender_art/island/dress.py

# The terrain, its foliage layers (which name the plants above) and its footsteps.
cargo run --release -p ackee_engine --example make_terrain_assets

# A look at the geometry in Blender without the engine (Workbench, back faces culled).
G:/Blender/blender.exe --background --factory-startup --python tools/blender_art/island/preview.py \
    -- --export tools/blender_art/island/export --out preview.png --only palm,jetty,ruin
```

| Script | |
|---|---|
| `ground.py` | The terrain generator's height, slope and splat arithmetic in Python, so the dressing stands on the ground it will meet in the engine. |
| `shapes.py` | Noise in three dimensions, an icosphere, and rocks sculpted from one: chiselled by planes into broad fractured faces, then weathered by fractal noise along the normal (drawn out vertically into the flutes of jointed rock for the cliffs). |
| `plants.py` | The coconut palm (three levels made by hand: fronds drop out and the trunk loses sides), the sea-grape bush (two) and the grass tufts (two). |
| `structures.py` | The jetty, the driftwood, the lighthouse (tower, ironwork, glazing) and the keeper's ruined cottage. |
| `build.py` | Runs the above in Blender and exports one `.glb` per model (the plants with their atlas embedded and their materials made double-sided and alpha-masked), with `counts.json`. |
| `textures.py` | Every texture: the four ground layers (albedo with the blend height in alpha, normal, ORM), rock, weathered wood, whitewash, masonry, painted iron, and the palm, bush and grass atlases. |
| `import.sh` | `ackee import` for every model, with the preset each takes. |
| `dress.py` | Writes the scene's dressing: the jetty, driftwood, rocks, cliffs, the lighthouse and the ruin. |
| `preview.py` | A Workbench render of the export, for checking geometry. |

The builders are the villa's `lib.py`, imported from `tools/blender_art/villa`, and the noise,
normal and cavity helpers its `textures.py`'s; changing either changes the island's bytes too.

No `.blend` file is committed: nothing here needed hands in Blender's interface.

**The plants' levels are named `_mid` and `_far`, not `_lod1`:** `ackee import` reads a node named
`<name>_LOD<n>` (in any case) as an authored level of `<name>`, and an object called `palm_lod1`
alone in its file was imported as the second level of a model with no first, written out again
beside itself as `palm_lod1_LOD1.glb`.

## What is where

- **The ground** wears four procedural layers in place of the tiling colour noise it had: coral
  sand with wind ripples, coastal turf with dry and bare patches, gravelly earth, and weathered
  volcanic rock with lichen, each with a normal and an occlusion-roughness-metallic map. The
  footsteps still follow the layers by name.
- **Plants:** the palms the tiles paint are Blender palms with two coarser levels and, past 160 m,
  the foliage layer's octahedral impostor baked from the last (Phase 51g); a new scatter layer
  grows sea-grape bushes from the grass density map, more thinly than the grass; the grass grown
  from the density map stays, with tufts made in Blender.
- **Dressing**, written into `level.ron` by `dress.py`: the jetty off the beach 150 m west of the
  walk; six pieces of driftwood along the tide line; rocks over the beaches and hills on a jittered
  70 m lattice (the bigger ones with a stone or two beside them); nine cliffs where the cap's slopes
  are steepest; the lighthouse on the cap's top with the ruin of its keeper's cottage beside it.
  The boulders that roll down the hill are a Blender rock now, still the 0.6 m ball they were.
- **Gameplay is untouched.** The walk the parity run replays, the long walk inland the engine's
  test makes and the slope the boulders roll down are kept clear of anything solid, and the
  dressing's entities have no names, so the reports are the ones the undressed island gave. What
  is solid elsewhere collides as its own mesh: a convex hull for a rock or a cliff, the triangles
  for the jetty, the tower and the ruin. The driftwood has no collider: the walker steps over it.

## Budgets

Set before modelling, as 71b asks, and checked against what was built.

| | Budget | Built |
|---|---|---|
| Source triangles, all models | 150 k | **70.7 k** (21 models; `counts.json`) |
| — a rock | 6 k | 5.1 k, with generated levels of 2.6 k and 1.3 k |
| — a cliff | 25 k | 20.5 k, with generated levels of 10.2 k and 5.1 k |
| — the palm, at its finest | 1.5 k | 840, with levels of 172 and 52, then the impostor |
| — the bush | 400 | 208, with a level of 22 |
| — the jetty, the lighthouse (three models), the ruin | 10 k together | 6.1 k |
| Texture memory, loose files (RGBA8 with mips) | 64 MiB | **44.7 MiB** (the ground's twelve maps 16.0, the rock's 16.0, wood, whitewash, masonry and iron 12.7); the island cooks them uncompressed, for parity |
| Committed binaries the phase added to `samples/terrain_assets` | 25 MiB | **15.8 MiB** (models 5.1, textures 10.7) |

**Virtual geometry** was not used: the villa found that it does not hold parity yet (71h), and
nothing here is detailed enough to need it; the cliffs, the largest, have generated levels.
