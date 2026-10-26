# What is in `samples/villa_assets`, and where it came from

Everything here was made for this repository and is released under **CC0 1.0** (no rights
reserved); the visitor is CC0 for the reason given below. Nothing was downloaded, bought, scanned
or photographed: the models are built by scripts in Blender, the textures are painted by
arithmetic, and the visitor is baked from the character creator's pack. Running the scripts again
on the pinned versions writes the same bytes (`tools/blender_art/villa/README.md`).

The villa follows Andrea Palladio's La Rotonda as he published it in 1570, a design long out of
copyright; `reference/README.md` lists the sources and what was taken from each. No photograph of
any building is in the repository.

## The models

Made in Blender 5.2.2 by `tools/blender_art/villa/build.py` and brought in by `ackee import`
(`tools/blender_art/villa/import.sh`); each `models/<name>.glb.model.ron` records the import's
source, the source's hash and the settings. Made for the Ackee engine; CC0 1.0.

| File | What it is | Script |
|---|---|---|
| `models/villa_plaster.glb` | The walls inside and out, the passage vault, the drum, the lantern, the portico ceilings | `architecture.py` |
| `models/villa_stone.glb` | Cornices and string courses, the porticos' entablatures and pediments, window and door surrounds, the steps and their walls, the pedestals, the hall's balcony and balustrade, the terrace wall | `architecture.py` |
| `models/villa_roof.glb` | The hipped roof, the porticos' gables, the stepped dome and the lantern's cap | `architecture.py` |
| `models/villa_paving.glb`, `models/villa_terrazzo.glb` | The porticos' and the terrace's floors; the hall's and the passage's | `architecture.py` |
| `models/villa_fresco_wall.glb`, `models/villa_fresco_dome.glb` | The hall's painted walls and dome, with the UVs that lay the paintings on | `architecture.py` |
| `models/villa_doors.glb`, `models/villa_shutters.glb` | Every door (the south pair open) and every window's shutters | `architecture.py` |
| `models/villa_lawn.glb`, `models/villa_gravel.glb`, `models/villa_oculus.glb` | The lawn, the gravel walks, and the disc of sky at the top of the lantern | `architecture.py` |
| `models/column.glb`, `models/column_LOD1.glb`, `models/column_LOD2.glb` | The Ionic column, placed thirty-two times, and its two generated levels | `orders.py` |
| `models/statue_a.glb`, `models/statue_b.glb`, `models/statue_c.glb` and their `_LOD1`, `_LOD2` | Three draped figures for the pediments and the stair pedestals, and their generated levels | `statues.py` |
| `models/cabinet.glb`, `models/armillary.glb`, `models/armillary_stand.glb`, `models/decanter.glb`, `models/bowl.glb`, `models/sofa.glb`, `models/candelabrum.glb`, `models/table.glb`, `models/cypress.glb` | The props and the cypress, each with two coarser levels (`*_LOD1.glb`, `*_LOD2.glb`) that the import made with its simplifier | `props.py` |
| `models/*.glb.model.ron` | Each model's import settings | `ackee import` |
| `import_presets/villa_prop.importpreset.ron` | The props' import preset | written by hand |

## The textures

Painted by `tools/blender_art/villa/textures.py` (Python, NumPy and Pillow) from fixed seeds:
noise shaped in the frequency domain so every map tiles, and drawing for the patterned ones. Made
for the Ackee engine; CC0 1.0.

| Files | What they are |
|---|---|
| `textures/stone_{albedo,normal,orm}.png` | Pietra di Vicenza: a pale, warm limestone with pores and faint veins |
| `textures/plaster_{albedo,normal,orm}.png` | Marmorino lime render, mottled and trowel-marked |
| `textures/roof_{albedo,normal,orm}.png` | Coppi, half-round terracotta tiles in courses, with lichen |
| `textures/terrazzo_{albedo,orm}.png` | Terrazzo veneziano: marble chips of six colours in a pink binder, polished |
| `textures/paving_{albedo,normal,orm}.png` | Limestone slabs in a running bond |
| `textures/fresco_wall_albedo.png` | A bay of feigned architecture: pilasters, a landscape, a marbled dado, a garland frieze. **Painted for this sample**; no fresco is copied |
| `textures/fresco_dome_albedo.png` | An eighth of the dome: sky towards the oculus, painted coffers, a gilded rib. **Painted for this sample** |
| `textures/wood_{albedo,normal,orm}.png` | Walnut, for the doors and (painted green) the shutters |
| `textures/grass_{albedo,normal,orm}.png`, `textures/gravel_{albedo,normal,orm}.png`, `textures/foliage_albedo.png` | The lawn, the walks and the cypresses |
| `materials/*.material.ron` | Which maps each surface wears; written by hand |

## The visitor

Baked by `cargo run -p ackee_engine --example make_villa_character` from a recipe of eight
sliders, the *tan* skin, hazel eyes, the short crop and the casual suit, without the face shapes
(he is never close enough for an expression to read).

**His body, skin, eyes, hair, clothes and their maps come out of `content/humans`**, the
processed subset of **MakeHuman's CC0 asset library** that the character creator bakes from;
every piece of it was released as CC0 by its authors, who are credited in
`content/humans/LICENSES.md`, and the processing is this repository's own code. His walk is the
portrait's (`crates/ackee_engine/examples/make_portrait_assets/clips.rs`), written by humanoid
role for this repository. So he is CC0 as well.

| Files | What they are |
|---|---|
| `Tomaso.glb`, `Tomaso_lod1.glb`, `Tomaso_lod2.glb`, `Tomaso.lods.ron` | The character and his two coarser levels |
| `Tomaso.character.ron` | What names all of it; his walk's footsteps are marked in it |
| `Tomaso.creator.ron` | The recipe he was baked from |
| `Tomaso.rig.ron`, `Tomaso.retarget.ron`, `Tomaso.ragdoll.ron` | His IK chains, humanoid roles and ragdoll bodies, worked out by the bake |
| `Tomaso.short_crop.ackhair` | The groom, re-rooted on his head |
| `Tomaso.*.material.ron`, `Tomaso_*.png` | His materials and their maps, from the pack |

## Written by hand

| File | What it is |
|---|---|
| `level.ron` | The scene |
| `downlight.ies` | A photometric profile written for this sample: an analytic ring with a dark core, peaking twenty-eight degrees off the axis. It is **not a measurement** of any real luminaire, and its header says so. A real one would come from a manufacturer and carry that manufacturer's terms. |
| `wax.diffusion.ron` | A diffusion profile for the candles: further than skin in every channel and much less red |
| `input.ron` | An empty input map. The villa drives itself. |
| `replays/tour.ron` | An empty replay: its job is to say how long a run is |
| `reference/README.md` | The references and the dimensions taken from them |

## The sky

There is no sky image. `sky_atmosphere` computes one from Rayleigh and Mie scattering, so what
the sun does to the light is arithmetic rather than a photograph, and there is no HDRI here to
license. The model is Hillaire's, published as a paper; the implementation is this
repository's.

## Size

The budget for this folder is 40 MiB (`tools/blender_art/villa/README.md`). The binaries are in
Git LFS (`.gitattributes`: `samples/**/*.glb` and `*.png`).

| Part | Size |
|---|---|
| The models and their levels (`models/*.glb`) | 9.6 MiB |
| The textures (`textures/*.png`) | 13.4 MiB |
| The visitor (`Tomaso*`) | 16.5 MiB |
| Everything else (text) | 0.1 MiB |
| **All of `samples/villa_assets`** | **39.6 MiB** |
