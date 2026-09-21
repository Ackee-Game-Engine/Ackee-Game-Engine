# What is in `samples/breachline_assets`, and where it came from

Everything here was written or generated for this repository. Nothing was downloaded, bought
or adapted from anywhere else, and there is nothing in it that cannot be redistributed under
the engine's own licence.

| File | What it is |
|---|---|
| `level.ron` | The freighter. Written by `scripts/make_breachline_level.py`, which also writes `samples/breachline_rust/src/layout.rs` so that the scene and the code agree about where things start. The machines, the guns and the pickups are the engine's primitives — cube, sphere, capsule — with a material on them; the ship is the textures and models below. |
| `textures/*.png` | The ship's surfaces, drawn by `scripts/make_breachline_art.py` with Pillow from seeded noise and shapes: deck, hull, ceiling and container as tiling sets (colour, normal, and occlusion-roughness-metal in one), `kit_*`, the trim sheet everything smaller is mapped onto, and `sign_*`, the sectors' names. No photographs and no scans. The lettering is Aileron, the typeface Pillow carries for `ImageFont.load_default(size=...)`, which is CC0. |
| `decals/*.png` | Floor chevrons and a stain, from the same script. |
| `models/*.gltf` | glTF, geometry only, written by the same two scripts out of boxes and cylinders: `door`, `crate` and `barrel`, which the game moves; `slab_*` and `plate_*`, the ship's decks, walls and signs, each made to measure with its UVs in metres; and `built_*`, everything in a sector that stands still and shares a material, merged into one mesh. |
| `sounds/*.wav` | Twenty-eight effects, synthesized by `scripts/make_breachline_sounds.py` from sine sweeps, filtered noise and envelopes. Seeded, so a rerun writes the same bytes. No recorded audio. |
| `input.ron` | An empty input map. Breachline reads keys and mouse buttons itself, because its bindings are the player's to change. |
| `replays/*.ron` | Scripted input, written by hand, for checking the game headless. |
