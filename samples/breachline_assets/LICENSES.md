# What is in `samples/breachline_assets`, and where it came from

Everything here was written or generated for this repository. Nothing was downloaded, bought
or adapted from anywhere else, and there is nothing in it that cannot be redistributed under
the engine's own licence.

All of it but the replays comes out of one program, the `make_breachline_assets` example in
`crates/ackee_engine/examples/`:

```bash
cargo run --release -p ackee_engine --example make_breachline_assets
cargo fmt -p breachline_rust
```

It is deterministic - the same bytes on every run and every machine - and it also writes
`samples/breachline_rust/src/layout.rs`, the tables the game's code reads, so that a scene and
the code that plays it cannot disagree about where things start.

| File | What it is |
|---|---|
| `level.ron`, `level_02.ron` … `level_10.ron` | The campaign's ten scenes. `level.ron` is the tutorial, the scene the game starts in and the backdrop of its main menu. Each also has a `_dev` twin, not checked in, with the `dev_mode` global set: shots aim themselves and nothing hurts, which is what a scripted replay - keys alone, which cannot aim - is played against. |
| `textures/*.png` | Drawn from seeded noise and shapes; no photographs and no scans. The tiling sets are a colour map, a normal map and one map with occlusion, roughness and metal in its three channels: `deck`, `hull`, `ceiling`, `container`, and the panel family the later levels wear (`wreck`, `foundry`, `biodome`, `spire`, `dread`, `nexus`); the ground family that terrain and caves are made of (`rock`, `regolith`, `basalt`, `snow`, `ice`, `soil`); `lava` and `grate`; `kit_*`, the trim sheet everything smaller is mapped onto; and `sign_*`, one for each door that says what is through it. The lettering is Hanken Grotesk SemiBold, which is in this repository at `crates/ackee_editor/fonts/` under the SIL Open Font Licence (`OFL-HankenGrotesk.txt` beside it); the font is rendered into the images and is not itself shipped here. |
| `textures/sky_stars.hdr` | An equirectangular sky of stars for the levels that can see out, placed from a seed. It is not a photograph or a star catalogue. |
| `content/weather/*.weather.ron` | The four weathers the two surface missions move between - `cinder_clear`, `cinder_storm`, `frost_snow`, `frost_blizzard` - written by hand. They live inside the assets rather than beside them because the cook packs the asset directory only. |
| `decals/*.png` | Floor chevrons, a stain and a scorch mark. |
| `terrain/*` | The ground of the two levels that are out of doors: a heightfield and its painted layers, each a function of place written in the level's own file. |
| `models/*.glb` | Binary glTF, geometry only, built out of chamfered boxes, cylinders and lumps of noise-displaced rock: what the game moves or places (`door`, `crate`, `barrel`, `item_*`, `target_*`, `machine_*`); `slab_*`, the decks, walls and ceilings, each made to measure with its UVs in metres; `plate_sign`; and `l<level>_*`, everything in a sector that stands still and shares a material, merged into one mesh. |
| `sounds/*.wav` | Sixty-two synthesized from sine sweeps, filtered noise and envelopes: fifty-three effects and a clap of thunder at 44.1 kHz, and eight ambience loops - `wind_bed`, `snow_bed`, `dust_bed`, `hum_bed`, `space_bed`, `lava_bed`, `biodome_bed`, `nexus_bed` - eight seconds each at half that rate, which is what lets a loop be long enough not to be heard coming round and still be a third of a megabyte. No recorded audio. |
| `input.ron` | An empty input map. Breachline reads keys and mouse buttons itself, because its bindings are the player's to change. |
| `replays/*.ron` | Scripted input, written by hand, for checking the game headless. |
