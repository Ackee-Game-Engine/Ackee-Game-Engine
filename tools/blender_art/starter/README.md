# The starter pack's art

Phase 91d's CC0 starter pack, `samples/starter_assets`, made the way the villa's and the night
market's art is: by scripts, deterministically, with fixed seeds and nothing downloaded. The
pack dresses the four `ackee new --template` games and is what the editor's Library tab lists
under "Starter pack" (`samples/starter_assets/pack.ron`).

```bash
# The textures, into samples/starter_assets/textures (a few seconds).
python tools/blender_art/starter/textures.py

# The sounds, into samples/starter_assets/sounds (a few seconds).
python tools/blender_art/starter/sounds.py

# The models, straight into samples/starter_assets/models (about ten seconds).
G:/Blender/blender.exe --background --factory-startup --python tools/blender_art/starter/build.py
```

| Script | |
|---|---|
| `models.py` | The props: crate, barrel, boulder, pillar, pine (trunk and crown), range target, gem, campfire logs and stones, modular wall. One material each; the maps are named by the pack's material files. |
| `character.py` | The mannequin: eleven bones, a figure of rounded blocks each bound to one bone, and the Idle, Walk, Run, Attack and Hit clips, each an NLA track the glTF exporter makes an animation of. |
| `build.py` | Runs the above in Blender 5.2.2 and exports one `.glb` per model, with `counts.json`. |
| `textures.py` | Every texture, 256 texels square, from the villa's noise helpers. |
| `sounds.py` | Every sound, 22,050 Hz mono, from oscillators, filtered noise and envelopes. |

The whole pack is about 1.9 MB, small enough to copy into every new project: 2,580 triangles of
models (the mannequin is 996 of them), 16 textures and 14 sounds.
