"""Packs the frames `render.py` rendered into the sprite sheets Ackee Blaster reads.

    python tools/blender_art/blaster/sheets.py

Reads `tools/blender_art/blaster/export/*.png` and writes `samples/blaster_assets/textures/`:

| Sheet | Frames | What |
|---|---|---|
| `ship.png`, `ship_normal.png` | 4 x 1 of 128 px | idle, then three frames of thrust |
| `ship_icon.png` | 64 px | the lives icon |
| `asteroid.png`, `asteroid_normal.png` | 8 x 3 of 128 px | three asteroids, a row each, eight frames of their tumble |
| `laser.png` | 4 x 1 of 32 x 128 px | the bolt, pulsing, in white for the sprite's tint to colour |
| `pickup.png`, `pickup_normal.png` | 8 x 1 of 128 px | a shield crystal turning in its ring (not spawned yet) |
| `explosion.png` | 5 x 2 of 128 px | the fireball, swelling, cooling and breaking up, then two empty frames |
| `smoke_sheet.png` | 4 x 2 of 128 px | the puffs of smoke the sparks leave, for the particles' flipbook |
| `nebula.png` | 1280 x 720 | the background |

A normal map's transparent texels are written as a flat normal (128, 128, 255) so that filtering at
a sprite's edge never leans the normal; its alpha is the colour sheet's.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
EXPORT = HERE / "export"
OUT = HERE.parents[2] / "samples" / "blaster_assets" / "textures"


def sheet(frames: list[str], columns: int, normal: bool = False) -> Image.Image:
    images = [Image.open(EXPORT / f).convert("RGBA") for f in frames if f]
    w, h = images[0].size
    # An empty name is an empty frame.
    images = [Image.open(EXPORT / f).convert("RGBA") if f else Image.new("RGBA", (w, h)) for f in frames]
    rows = (len(images) + columns - 1) // columns
    out = Image.new("RGBA", (w * columns, h * rows), (128, 128, 255, 0) if normal else (0, 0, 0, 0))
    for i, im in enumerate(images):
        if normal:
            flat = Image.new("RGBA", im.size, (128, 128, 255, 0))
            # Keep the normal's colour where there is surface, flat where there is none.
            mask = im.getchannel("A").point(lambda a: 255 if a > 0 else 0)
            flat.paste(im, (0, 0), mask)
            im = flat
        out.paste(im, ((i % columns) * w, (i // columns) * h))
    return out


def save(image: Image.Image, name: str) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    image.save(OUT / name, optimize=False, compress_level=9)
    print(f"wrote {name} {image.size[0]}x{image.size[1]} ({(OUT / name).stat().st_size // 1024} KiB)")


def main() -> None:
    save(sheet([f"ship_{i}.png" for i in range(4)], 4), "ship.png")
    save(sheet([f"ship_normal_{i}.png" for i in range(4)], 4, normal=True), "ship_normal.png")
    save(Image.open(EXPORT / "ship_icon.png").convert("RGBA"), "ship_icon.png")
    save(sheet([f"asteroid_{a}_{f}.png" for a in range(3) for f in range(8)], 8), "asteroid.png")
    save(sheet([f"asteroid_normal_{a}_{f}.png" for a in range(3) for f in range(8)], 8, normal=True),
         "asteroid_normal.png")
    save(sheet([f"laser_{i}.png" for i in range(4)], 4), "laser.png")
    save(sheet([f"pickup_{i}.png" for i in range(8)], 8), "pickup.png")
    save(sheet([f"pickup_normal_{i}.png" for i in range(8)], 8, normal=True), "pickup_normal.png")
    # Two empty frames after the fireball's eight: the animation plays once and rests on them
    # while the sparks and smoke finish.
    save(sheet([f"explosion_{i}.png" for i in range(8)] + ["", ""], 5), "explosion.png")
    save(sheet([f"smoke_{i}.png" for i in range(8)], 4), "smoke_sheet.png")
    save(Image.open(EXPORT / "nebula.png").convert("RGB"), "nebula.png")


if __name__ == "__main__":
    main()
