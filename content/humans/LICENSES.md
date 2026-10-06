# What is in `content/humans`, and where it came from

This pack is a processed subset of **MakeHuman's CC0 asset library**, put together by `crates/ackee_engine/examples/make_human_assets`, which is code in this repository. The base mesh, the morph targets, the rig and the skin weights come from MPFB2's copy of MakeHuman's data; the eyes, the teeth, the tongue, the brows, the lashes and the clothes from MakeHuman's system asset pack; the painted skins from the community `skins01` pack; and the fifty-two ARKit expressions from the `faceunits01` pack. **Every one of those was explicitly released as CC0**, which is why they can be here at all.

What this repository adds is the processing: the mesh is turned the right way up and scaled to metres, the sliders are differences between MakeHuman's own macro corners, the skeleton is measured off the shaped figure, the parts are fitted through their `.mhclo` proxies, the maps are cropped and scaled down, and the hair is grown on the scalp by `ackee_character::hair`. All of that is this repository's own work and is likewise released under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/), so every file below is CC0 whichever half of it you look at: use it for anything, with or without credit.

**MakeHuman's application code is AGPL-3.0 and MPFB's is GPL, and none of either was read or ported.** What `ackee_character::makehuman` implements is six file formats — Wavefront OBJ, `.target`, `.mhclo`, `.mhmat` and two JSON tables — from the data files themselves and from the published description of each. Nothing here downloads anything: `scripts/fetch-makehuman.ps1` and `scripts/fetch-makehuman.sh` fetch the five packs and MPFB2's data directory into `target/makehuman-src/` for whoever wants to rebuild this from source, and they are run by hand.

| File | What it is |
|---|---|
| `base.humanbase.glb` | The base human: the figure in 6 meshes with 18 sliders and the fifty-two ARKit expression shapes. From MakeHuman's CC0 library, processed here; CC0. |
| `skins/porcelain.png` | The `porcelain` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `skins/fair.png` | The `fair` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `skins/olive.png` | The `olive` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `skins/tan.png` | The `tan` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `skins/brown.png` | The `brown` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `skins/deep.png` | The `deep` skin, painted. From MakeHuman's CC0 library, scaled down here; CC0. |
| `eyes/blue.png` | An eye, painted. From MakeHuman's CC0 library, rewritten here into the chart the eye material reads; CC0. |
| `eyes/brown.png` | An eye, painted. From MakeHuman's CC0 library, rewritten here into the chart the eye material reads; CC0. |
| `eyes/brownlight.png` | An eye, painted. From MakeHuman's CC0 library, rewritten here into the chart the eye material reads; CC0. |
| `eyes/green.png` | An eye, painted. From MakeHuman's CC0 library, rewritten here into the chart the eye material reads; CC0. |
| `eyes/grey.png` | An eye, painted. From MakeHuman's CC0 library, rewritten here into the chart the eye material reads; CC0. |
| `hair/bob.ackhair` | The `bob` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `hair/long_straight.ackhair` | The `long_straight` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `hair/ponytail.ackhair` | The `ponytail` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `hair/short_crop.ackhair` | The `short_crop` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `hair/brows.ackhair` | The `brows` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `hair/lashes.ackhair` | The `lashes` groom: guide strands grown on the base's scalp. Generated and CC0. |
| `outfits/casual.glb` | The `Casual suit` outfit, fitted to the base body. From MakeHuman's CC0 library, processed here; CC0. |
| `outfits/dress.glb` | The `Elegant dress` outfit, fitted to the base body. From MakeHuman's CC0 library, processed here; CC0. |
| `outfits/jacket.glb` | The `Sports jacket` outfit, fitted to the base body. From MakeHuman's CC0 library, processed here; CC0. |
| `pack.ron` | The index: the sliders with their ranges and panels, the skin presets, the eye colours, the grooms and the outfits. |
| `LICENSES.md` | This file. |

## Credited in the files this was built from

The `.mhmat` and `.mhclo` headers of the assets used name these copyright holders, who released the work as CC0. They are reproduced because a CC0 dedication does not require credit and giving it anyway costs nothing.

- Copyright (C) 2020 Data Collection AB, https://www.datacollection.se
- Copyright (C) 2020 Joel Palmius
- Copyright (C) 2020 Jonas Hauquier

The community packs credit their authors in the pack's own JSON: the painted skins are by *onlytheghosts*, *callharvey3d*, *cutoff3d* and MakeHuman's own system pack; the face units are the `faceunits01` pack. The `olive` skin in particular is *young_african_female* by **callharvey3d** (`skins01`, node 802), which is the sharpest natural young-female skin in the library by measured cheek detail and is what the portrait sample wears. The `skins01`, `faceunits01`, `eyebrows01` and `eyelashes01` packs and MakeHuman's system assets are all CC0 as published on `files2.makehumancommunity.org`.

**No skin in either pack ships a normal, bump or specular map** -- several `.mhmat` files set a `bump` or `normal` shader flag with nothing behind it, and two more name a map in a commented-out line. Anything a character needs beyond a diffuse is therefore generated or derived at bake time: `ackee_character::head` derives a normal and a cavity from the diffuse's own high-frequency luminance, and `ackee_character::skin` and `ackee_character::weave` generate the pore and cloth maps from value noise. Both are CC0 either way.
