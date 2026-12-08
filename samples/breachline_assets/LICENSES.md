# What is in `samples/breachline_assets`, and where it came from

Everything here was written or generated for this repository. Nothing was downloaded, bought
or adapted from anywhere else, and there is nothing in it that cannot be redistributed under
the engine's own licence.

| File | What it is |
|---|---|
| `level.ron` | The freighter. Written by `scripts/make_breachline_level.py`, which also writes `samples/breachline_rust/src/layout.rs` so that the scene and the code agree about where things start. Every shape in it is one of the engine's primitives — cube, sphere, capsule — with a material on it. |
| `sounds/*.wav` | Twenty effects, synthesized by `scripts/make_breachline_sounds.py` from sine sweeps, filtered noise and envelopes. Seeded, so a rerun writes the same bytes. No recorded audio. |
| `input.ron` | The game's input actions and their default keys and mouse buttons, written by hand; the player's own are kept beside the settings. |
| `replays/*.ron` | Scripted input, written by hand, for checking the game headless. |
| `tags.ron`, `effects/*.effect.ron` | The game's gameplay tags and the effects of a hit and a medkit, written by hand. |
