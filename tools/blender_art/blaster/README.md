# Ackee Blaster's art

Phase 71f remakes Blaster's sprites in Blender: the ship, three asteroids, the laser, a pickup,
the explosion's fireball and smoke, and the nebula are modelled and lit there and rendered
orthographically into sprite sheets with frame animation, each sprite with depth also into a
normal map for Phase 58c's 2D lights. Blaster stays a 2D game: what is drawn changed, and what the
game does did not, so its replay and Phase 5's packaging test keep their meaning. **The committed
sheets in `samples/blaster_assets/textures` are the reference**; these scripts are how they were
made and how to make them again.

## Pinned versions

| Tool | Version | What it makes |
|---|---|---|
| Blender | **5.2.2 LTS** (hash `d13f752e3b9c`, built 2026-09-15), at `G:\Blender\blender.exe` on the reference machine | Every frame: Cycles on the CPU, a fixed seed and sample count, no denoiser, ray-marched volumes |
| Python | 3.12.10 | `sheets.py` |
| Pillow | 12.3.0 | `sheets.py`'s packing and PNG encoding |

The version matters more than for a model: a renderer's sampling and its colour management are
part of what a pixel is, so another Blender renders the same scene a few levels differently.

## Making it all again

```bash
# Every frame, into tools/blender_art/blaster/export (about six minutes on the reference
# machine's Ryzen 5 7600 with four threads; the nebula's volumes are most of it).
G:/Blender/blender.exe --background --factory-startup \
    --python tools/blender_art/blaster/render.py -- --out tools/blender_art/blaster/export

# Packed into the sheets the game reads, in samples/blaster_assets/textures.
python tools/blender_art/blaster/sheets.py
```

`--only ship,icon,asteroids,laser,pickup,explosion,smoke,nebula` renders just those, and
`ACKEE_ART_PREVIEW=4` renders everything at a quarter of the size for a quick look (never for the
committed sheets).

| Script | |
|---|---|
| `render.py` | The stage (an orthographic camera looking down at the XY plane, a key, fill and rim light), the procedural materials (painted hull plates, cratered rock, light, clouds of gas), the models (the ship from the villa's mesh builder, the asteroids from the island's rocks, the bolt, the crystal and its ring, volumes for the fireball, the smoke and the nebula) and the renders. A normal map is the same frame again with every surface's normal turned into the camera's space and written with the view transform off. |
| `sheets.py` | Packs the frames into sheets, with flat normals where a normal map is empty. |

## What is drawn, and how the game uses it

| Sheet | Frames | In the game |
|---|---|---|
| `ship.png`, `ship_normal.png` | 4 × 1 of 128 px | frame 0 idle; `Thrust` plays 1–3 while the ship climbs |
| `ship_icon.png` | 64 px | the HUD's lives |
| `asteroid.png`, `asteroid_normal.png` | 8 × 3 of 128 px | three rocks, a row each; `Spin`, `SpinB`, `SpinC` tumble through a row at 12 frames a second, and the `Asteroid` component picks a row from where it spawned (both languages; a look only, the collider is the same) |
| `laser.png` | 4 × 1 of 32 × 128 px | `Pulse`, under the sprite's HDR tint |
| `explosion.png` | 5 × 2 of 128 px | `Burst`, once, behind the sparks: eight frames of fireball, then two empty ones it rests on until the sparks and smoke finish |
| `smoke_sheet.png` | 4 × 2 of 128 px | the smoke puffs' flipbook, tinted by the particles |
| `pickup.png`, `pickup_normal.png` | 8 × 1 of 128 px | **not used yet**: Blaster has no pickups, and adding them is gameplay, which Phase 71 leaves alone |
| `nebula.png` | 1280 × 720 | the background |

The sprites name their normal maps (`normal_map` on the ship and the asteroids); the scene has no
2D lights yet, and a sprite with a normal map and no light to read it draws as it did.

## Budgets

| | Budget | Built |
|---|---|---|
| Committed sprite sheets | 4 MiB | **1.9 MiB** |
| Texture memory, loose (RGBA8 with mips) | 16 MiB | **12.1 MiB** |
| A full render of every frame | 10 minutes | about 6 minutes |
