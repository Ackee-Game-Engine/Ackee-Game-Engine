# The starter pack, and where it came from

Everything in `samples/starter_assets` was made in this repository for Ackee (Phase 91d) and is
released under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/): use it for
anything, in any game, with or without credit. Nothing here was downloaded, scanned, recorded or
photographed. `ackee new --template` copies this directory (all but the other templates' levels)
into a new project's `assets/`, and this file comes with it.

| Files | How they were made |
|---|---|
| `models/*.glb` | Built from code in Blender 5.2.2 by `tools/blender_art/starter/build.py` (`models.py` for the props, `character.py` for the rigged and animated mannequin), with the villa's builders (`tools/blender_art/villa/lib.py`). |
| `textures/*.png` | Painted by arithmetic (filtered noise from fixed seeds) by `tools/blender_art/starter/textures.py`, with NumPy and Pillow. |
| `sounds/*.wav` | Synthesised from oscillators, filtered noise and envelopes by `tools/blender_art/starter/sounds.py`. |
| `materials/*.material.ron`, `prefabs/*.ron`, `effects/*.ron` | Written by hand for the pack. |
| `pack.ron` | The pack's catalogue, which the editor's Library tab reads. |
| `fps*`, `third_person*`, `top_down*`, `survival*` | The four starter templates' levels, input maps, gameplay effects, prefabs and replays, written by hand. |

Running the three scripts again on the pinned versions (Blender 5.2.2, Python 3.12, NumPy 2.5 and
Pillow 12.3, as the villa's README lists) writes the same files.
