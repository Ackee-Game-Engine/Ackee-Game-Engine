# What is in `samples/import_gallery_assets`, and where it came from

Everything here was made for the Ackee engine, in this repository, and is released under
**CC0 1.0** (no rights reserved): take any of it for anything. Nothing was downloaded, bought,
scanned or adapted from anywhere else.

The sources in `source/` stand in for what other tools hand a developer, and they were written
by `crates/ackee_import/examples/make_import_gallery_assets.rs` rather than by those tools:
the FBX by the same small FBX writer the importer's tests use, the OBJ and MTL as text, the
compressed glTF with meshoptimizer's encoder, and the texture maps from a hash with the `image`
crate. Everything in `models/` and `textures/` is what the engine's import pipeline
(`ackee import --into`, `ackee_import::texture_set`) wrote from those sources, run by the same
example. Running it again writes the same bytes.

## The sources

| File | What it is | Licence |
|---|---|---|
| `source/plinth.fbx` | A plinth as 3ds Max or Blender would export it: binary FBX 7.4, centimetres, Z up, `Plinth_LOD0` with mouldings, `Plinth_LOD1` without, a `UCX_Plinth_00` collision hull, and 3ds Max physical materials. Made for the Ackee engine. | CC0 1.0 |
| `source/knot.obj` | A (2, 3) torus knot, positions and faces only. Made for the Ackee engine. | CC0 1.0 |
| `source/knot.mtl` | The knot's gold, with the PBR extension's `Pr` and `Pm`. Made for the Ackee engine. | CC0 1.0 |
| `source/vase.glb` | A fluted vase turned from a profile, compressed with `EXT_meshopt_compression` and `KHR_mesh_quantization`. Made for the Ackee engine. | CC0 1.0 |
| `source/tiles/gallery_tiles_diff.png` | Base colour of a set of slate floor tiles, in Poly Haven's naming. Made for the Ackee engine. | CC0 1.0 |
| `source/tiles/gallery_tiles_nor_dx.png` | The tiles' normal map, the DirectX way up. Made for the Ackee engine. | CC0 1.0 |
| `source/tiles/gallery_tiles_rough.png` | The tiles' roughness. Made for the Ackee engine. | CC0 1.0 |
| `source/tiles/gallery_tiles_ao.png` | The tiles' ambient occlusion. Made for the Ackee engine. | CC0 1.0 |
| `source/tiles/gallery_tiles_disp.png` | The tiles' displacement (height). Made for the Ackee engine. | CC0 1.0 |

## What the import made of them

| File | What it is | Licence |
|---|---|---|
| `models/plinth.glb` | The plinth, imported from `source/plinth.fbx`: metres, Y up, its blocks merged by material. Made for the Ackee engine. | CC0 1.0 |
| `models/plinth.glb.model.ron` | The plinth's settings: the import that made it, its levels of detail and its collider. | CC0 1.0 |
| `models/plinth_LOD1.glb` | The plinth's coarser level, from the FBX's `Plinth_LOD1`. Made for the Ackee engine. | CC0 1.0 |
| `models/plinth_UCX0.glb` | The plinth's convex collision hull, from the FBX's `UCX_Plinth_00`. Made for the Ackee engine. | CC0 1.0 |
| `models/knot.glb` | The knot, imported from `source/knot.obj` and its MTL. Made for the Ackee engine. | CC0 1.0 |
| `models/knot.glb.model.ron` | The knot's settings: the import that made it and its generated levels. | CC0 1.0 |
| `models/knot_LOD1.glb` | The knot at half its triangles, made by the importer's simplifier. Made for the Ackee engine. | CC0 1.0 |
| `models/knot_LOD2.glb` | The knot at a quarter of its triangles, the same way. Made for the Ackee engine. | CC0 1.0 |
| `models/vase.glb` | The vase, decoded from `source/vase.glb` into a plain glTF. Made for the Ackee engine. | CC0 1.0 |
| `models/vase.glb.model.ron` | The vase's settings: the import that made it. | CC0 1.0 |
| `textures/gallery_tiles.material.ron` | The material the tile maps make. | CC0 1.0 |
| `textures/gallery_tiles_diff.png` | The base colour map, copied from the source. Made for the Ackee engine. | CC0 1.0 |
| `textures/gallery_tiles_nor_dx.png` | The normal map, copied from the source. Made for the Ackee engine. | CC0 1.0 |
| `textures/gallery_tiles_nor_dx.png.texture.ron` | The normal map's side-car, which turns its green over (`flip_green`). | CC0 1.0 |
| `textures/gallery_tiles_orm.png` | Occlusion in red and roughness in green, packed from the two source maps. Made for the Ackee engine. | CC0 1.0 |
| `textures/gallery_tiles_disp.png` | The height map, copied from the source. Made for the Ackee engine. | CC0 1.0 |

## Written by hand

| File | What it is | Licence |
|---|---|---|
| `level.ron` | The scene: the imported models on the imported plinths, the tiles on the floor, the lights and the camera. | CC0 1.0 |
| `input.ron` | An empty input map. The gallery drives itself. | CC0 1.0 |
| `replays/tour.ron` | An empty replay: its job is to say how long a run is. | CC0 1.0 |
| `LICENSES.md` | This file. | CC0 1.0 |

There is no sky image and no HDRI: the room is lit by its spot lights, and what the gold and
the glaze reflect is the room itself, through a reflection probe.
