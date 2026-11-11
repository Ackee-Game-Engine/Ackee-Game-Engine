# The villa's art

Everything in `samples/villa_assets` that is not text written by hand is made here, by scripts,
deterministically: fixed seeds, no clock, no unseeded random source, nothing downloaded. Phase 71
remakes the villa (Phase 19's photoreal benchmark) as Palladio's La Rotonda;
`samples/villa_assets/reference/README.md` says what it follows and where from.

## Pinned versions

| Tool | Version | What it makes |
|---|---|---|
| Blender | **5.2.2 LTS** (hash `d13f752e3b9c`, built 2026-09-15), at `G:\Blender\blender.exe` on the reference machine | Every model, through its bundled glTF exporter |
| Python | 3.12.10 | `textures.py` |
| NumPy | 2.5.3 | `textures.py`'s noise (PCG64 and FFT) |
| Pillow | 12.3.0 | `textures.py`'s drawing and PNG encoding |

The version matters because a different exporter or encoder writes different bytes for the same
mesh or image, and `ackee import` records a hash of each source: a model exported by another
Blender is the same model and a different file, and its settings will say its source changed.

## Making it all again

```bash
# The textures, into samples/villa_assets/textures (about 20 s).
python tools/blender_art/villa/textures.py

# The models, into tools/blender_art/villa/export (a few seconds; the folder is not committed).
G:/Blender/blender.exe --background --factory-startup \
    --python tools/blender_art/villa/build.py -- --out tools/blender_art/villa/export

# Through the engine's import pipeline into samples/villa_assets/models, recording each
# model's settings beside it.
bash tools/blender_art/villa/import.sh

# The visitor, from the character creator's pack.
cargo run -p ackee_engine --example make_villa_character

# A look at the geometry in Blender without the engine (Workbench, one frame).
G:/Blender/blender.exe --background --factory-startup --python tools/blender_art/villa/preview.py \
    -- --export tools/blender_art/villa/export --out preview.png \
       --camera 30,15,50 --target 0,3,-11.78
```

| Script | |
|---|---|
| `lib.py` | The mesh builder: boxes, lathes, mouldings swept along a path, walls with openings cut in them, tubes; and the Blender side, which turns a builder into an object and exports it. Engine coordinates throughout (+Y up). |
| `architecture.py` | The block and podium, the four porticos (floors, steps and their walls, entablature, pediment, roof), the hipped roof, drum, stepped dome and lantern, the south passage, the round hall with its balcony and dome, and the terrace and garden. One builder per material. |
| `orders.py` | The Ionic column: Attic base, shaft with entasis, capital with eggs, volutes, bolsters and abacus. |
| `statues.py` | Three draped figures, modelled in metaballs and thinned to a budget. |
| `props.py` | The cabinet, armillary sphere and its stand, decanter, bowl, settee, candelabrum, table and cypress. |
| `build.py` | Runs all of the above in Blender and exports one `.glb` per model, with `placements.json` (where the columns, statues and trees go, and every model's triangle count). |
| `textures.py` | Every texture, procedurally: stone, plaster, roof tiles, terrazzo, paving, the two frescoes, walnut, grass, gravel and foliage. |
| `import.sh` | `ackee import` for every model, with the preset each takes. |
| `preview.py` | A Workbench render of the export, for checking geometry. |

No `.blend` file is committed: nothing here needed hands in Blender's interface, and a script
is a smaller, reviewable source than a binary scene.

## Budgets

Set before modelling started (Phase 71b asks for them first), and checked against what was built.

| | Budget | Built |
|---|---|---|
| Source triangles, all models | 400 k | **166 k** (25 models; `placements.json`) |
| — architecture, twelve models, ordinary meshes | 60 k | 39.2 k |
| — the Ionic column, one model | 40 k | 26.7 k, with generated levels of 13.4 k and 6.7 k, placed 32 times |
| — the statues, three models | 60 k each | 20.0 k each (decimated to it), with generated levels of 10 k and 5 k, placed 20 times; built at 60 k for virtual geometry, and cut to 20 k when they left it, to keep the folder in its 40 MiB |
| — each prop at its finest level | 15 k | 0.7–14.0 k, with two generated levels each |
| — the cypress | 2 k | 1.16 k, placed 72 times |
| The visitor | the bake's own, 60 k at the finest level | 58.7 k, with levels of 17.9 k and 7.2 k |
| Texture memory of the house, loose files (RGBA8 with mips) | 96 MiB | **83.0 MiB**; the villa cooks them uncompressed, for parity (20.8 MiB if cooked to BC7/BC5) |
| — and the visitor's own maps, beside it | the bake's own | 24.3 MiB loose |
| Committed binaries in `samples/villa_assets` | 40 MiB | **39.6 MiB** (models 9.6, textures 13.4, the visitor 16.5) |

**Virtual geometry** was planned for the stonework whose detail is worth streaming and whose
instances are many -- the column (its volutes, eggs and mouldings, 32 placed) and the three statues
(built at 60 k triangles each, 20 placed) -- and both were built and drawn that way. Neither ships on it.
Parity found that a virtual column crossing the top of the frame drew its clusters differently from
run to run, and that on the Downlevel tier a loose run draws a virtual model's source mesh while a
packaged run draws its cooked proxy, so the statues broke packaged-against-loose parity there.
Both are items for Phase 86 (`docs/ROADMAP.md`, 71h); until they are fixed the column and the
statues have two generated levels of detail each, like the props, and turning them back into
virtual geometry is `virtual: true` in their `*.model.ron` and `Virtual(...)` in the scene. The
architecture was never going to be virtual: its walls and floors are a few large triangles each.
The visitor has the two coarser levels the character bake makes.
