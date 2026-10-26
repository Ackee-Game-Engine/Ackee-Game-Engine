"""The night market's textures, painted by arithmetic.

Every map the market's materials name is written here, into `samples/lights_assets/textures/`,
from fixed seeds: the cobbled street, the stalls' stained timber, the awnings' striped canvas in
three colourways, the crates' pine, the produce, the lanterns' paper (and the map of what glows),
the stall lamps and grills, and the six signs, painted for the sample as pictures (a bowl of
noodles, a fish, a teapot, fruit, a lantern and a spice jar) so there is no lettering to license
or translate. Nothing is downloaded, scanned or photographed, and running it again on the pinned
versions writes the same bytes.

    python tools/blender_art/market/textures.py [name ...]

The noise, normal and cavity helpers are the villa's (`tools/blender_art/villa/textures.py`).
"""

from __future__ import annotations

import importlib.util
import math
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "samples" / "lights_assets" / "textures"

_spec = importlib.util.spec_from_file_location("villa_textures", HERE.parent / "villa" / "textures.py")
vt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vt)

rng = vt.rng
spectral = vt.spectral
blur_periodic = vt.blur_periodic
normal_map = vt.normal_map
cavity = vt.cavity
to_u8 = vt.to_u8
srgb = vt.srgb
colour = vt.colour


def save(name: str, data: np.ndarray, mode: str = "RGB") -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    Image.fromarray(to_u8(data), mode).save(OUT / name, optimize=False, compress_level=9)
    print(f"wrote {name} ({(OUT / name).stat().st_size // 1024} KiB)")


def save_orm(name: str, occlusion: np.ndarray, roughness: np.ndarray, metallic: np.ndarray | float = 0.0) -> None:
    metal = metallic if isinstance(metallic, np.ndarray) else np.full_like(roughness, metallic)
    save(name, np.stack([occlusion, roughness, metal], axis=-1))


def norm01(a: np.ndarray) -> np.ndarray:
    return (a - a.min()) / max(a.max() - a.min(), 1e-9)


def from_image(img: Image.Image) -> np.ndarray:
    return np.asarray(img).astype(np.float64) / 255.0


# ----- the street -------------------------------------------------------------------------------


def cobbles() -> None:
    """Granite setts in courses, two metres in the image: each stone domed and a little out of
    true, its own tone, the joints sunk and dark with grime, the tops worn smooth and wetter in
    the joints (rougher on the stone, glossier where the damp lies)."""
    n = 1024
    rows = 16
    h = n / rows
    stones = Image.new("L", (n, n), 0)
    tones = Image.new("L", (n, n), 0)
    ids = Image.new("L", (n, n), 0)
    d, dt = ImageDraw.Draw(stones), ImageDraw.Draw(tones)
    r = rng(3001)
    k = 0
    for row in range(rows):
        x = (row % 2) * h * 0.55 - r.random() * 10.0
        while x < n:
            w = h * (0.9 + 0.55 * r.random())
            inset = 3.0 + 2.0 * r.random()
            y0 = row * h + inset + (r.random() - 0.5) * 3
            y1 = (row + 1) * h - inset + (r.random() - 0.5) * 3
            tone = int(90 + 165 * r.random())
            for ox in (-n, 0, n):
                box = [x + ox + inset, y0, x + ox + w - inset, y1]
                d.rounded_rectangle(box, radius=h * 0.3, fill=255)
                dt.rounded_rectangle(box, radius=h * 0.3, fill=tone)
            x += w
            k += 1
    mask = from_image(stones.filter(ImageFilter.GaussianBlur(1.0)))
    tone = from_image(tones)
    # Each stone domed: the blurred mask is high in the middle of a stone, falling to its edge.
    dome = from_image(stones.filter(ImageFilter.GaussianBlur(h * 0.22)))
    grain = spectral(n, 3002, 0.9, low=40)
    broad = spectral(n, 3003, 2.0, low=1, high=8)
    grime = np.clip((spectral(n, 3004, 1.6, low=3, high=40) - 0.45) * 2.0, 0, 1)
    height = 0.55 * dome * mask + 0.12 * grain * mask
    shade = (0.55 + 0.35 * tone + 0.12 * (grain - 0.5)) * mask + 0.22 * (1 - mask)
    shade = shade * (0.9 + 0.2 * (broad - 0.5)) * (1 - 0.25 * grime)
    granite = colour((0.33, 0.31, 0.3), shade)
    warm = colour((0.36, 0.3, 0.25), shade)
    mix = np.clip(spectral(n, 3005, 1.4, low=4, high=60) * 1.5 - 0.3, 0, 1)
    albedo = granite * (1 - mix[..., None]) + warm * mix[..., None]
    save("cobbles_albedo.png", albedo)
    save("cobbles_normal.png", normal_map(height, 9.0))
    rough = np.clip(0.62 + 0.18 * mask * (grain - 0.3) - 0.25 * (1 - mask) + 0.1 * grime, 0.05, 1.0)
    save_orm("cobbles_orm.png", cavity(height, 4.0) * 0.6 + 0.4, rough)


# ----- timber -------------------------------------------------------------------------------------


def boards(n: int, seed: int, board: int, base: tuple[float, float, float], dark: float) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Boards running up the image, `board` pixels wide: grain, a gap between boards, a tone per
    board. Albedo, height and roughness."""
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    warp = spectral(n, seed, 2.4, low=1, high=6)
    rings = np.sin((u * n / board * 3.0 + warp * 2.0) * math.tau)
    column = (np.mgrid[0:n, 0:n][1] // board).astype(np.int64)
    tone = np.array([vt.rng(seed + 1 + int(c)).random() for c in range(n // board + 1)])[column]
    edge = np.mod(np.mgrid[0:n, 0:n][1], board).astype(np.float64)
    gap = ((edge < 2) | (edge > board - 2)).astype(np.float64)
    fibre = spectral(n, seed + 99, 0.9, low=30)
    height = 0.6 + 0.15 * rings + 0.1 * (fibre - 0.5) - 0.6 * gap
    shade = (0.75 + 0.22 * (tone - 0.5) + 0.1 * rings + 0.1 * (fibre - 0.5)) * (1 - dark * gap)
    albedo = colour(base, shade)
    rough = np.clip(0.7 + 0.1 * (fibre - 0.5) + 0.2 * gap, 0, 1)
    return albedo, height, rough


def stall_wood() -> None:
    """The stalls' frames, counters and back boards: dark-stained timber, a metre in the image."""
    albedo, height, rough = boards(512, 3101, 64, (0.17, 0.1, 0.06), 0.7)
    save("stall_wood_albedo.png", albedo)
    save("stall_wood_normal.png", normal_map(height, 3.0))
    save_orm("stall_wood_orm.png", cavity(height, 2.0) * 0.4 + 0.6, rough)


def pine() -> None:
    """The crates' slats: pale, knotty pine, rough-sawn."""
    albedo, height, rough = boards(512, 3201, 128, (0.52, 0.38, 0.22), 0.5)
    knots = (rng(3209).random((512, 512)) > 0.99993).astype(np.float64)
    knots = np.clip(blur_periodic(knots, 6.0) * 180.0, 0.0, 1.0)
    albedo = albedo * (1 - 0.6 * knots[..., None])
    save("pine_albedo.png", albedo)
    save("pine_normal.png", normal_map(height - 0.3 * knots, 3.0))
    save_orm("pine_orm.png", cavity(height, 2.0) * 0.4 + 0.6, np.clip(rough + 0.1, 0, 1))


# ----- canvas -------------------------------------------------------------------------------------


def awnings() -> None:
    """Striped canvas: the weave (a normal map shared by all three) under bold stripes in three
    colourways, faded at the folds. The stripes run down the slope of the awning (V)."""
    n = 512
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    weave = 0.5 + 0.25 * np.sin(u * n * math.pi * 0.5) * np.sin(v * n * math.pi * 0.5)
    slub = spectral(n, 3301, 0.8, low=40)
    fade = spectral(n, 3302, 2.0, low=1, high=6)
    stripe = (np.floor(u * 8.0) % 2).astype(np.float64)
    stripe = blur_periodic(stripe, 0.8)
    height = 0.6 * weave + 0.4 * slub
    save("canvas_normal.png", normal_map(height, 1.5))
    save_orm("canvas_orm.png", np.ones((n, n)) * 0.95, np.clip(0.85 + 0.08 * (slub - 0.5), 0, 1))
    cream = (0.62, 0.55, 0.42)
    for name, col in (("red", (0.5, 0.05, 0.035)), ("teal", (0.02, 0.27, 0.28)), ("gold", (0.6, 0.38, 0.05))):
        shade = 0.85 + 0.12 * (slub - 0.5) + 0.1 * (weave - 0.5) + 0.12 * (fade - 0.5)
        a = colour(col, shade)
        b = colour(cream, shade)
        save(f"awning_{name}_albedo.png", a * stripe[..., None] + b * (1 - stripe[..., None]))


# ----- produce, lanterns, lamps and grills ---------------------------------------------------------


def produce() -> None:
    """A 4 x 4 atlas of fruit and vegetables, one kind a cell, each speckled and shaded: the
    piles on the counters map each piece to a cell."""
    n = 512
    cell = n // 4
    kinds = [(0.75, 0.32, 0.02), (0.45, 0.6, 0.06), (0.55, 0.04, 0.03), (0.75, 0.6, 0.05),
             (0.25, 0.04, 0.12), (0.15, 0.35, 0.05), (0.8, 0.45, 0.25), (0.6, 0.15, 0.02),
             (0.35, 0.55, 0.1), (0.65, 0.5, 0.3), (0.82, 0.7, 0.4), (0.12, 0.2, 0.04),
             (0.7, 0.1, 0.1), (0.45, 0.25, 0.08), (0.85, 0.75, 0.15), (0.3, 0.12, 0.25)]
    speck = spectral(n, 3401, 0.6, low=60)
    broad = spectral(n, 3402, 1.8, low=2, high=20)
    v, u = np.mgrid[0:n, 0:n].astype(np.float64)
    out = np.zeros((n, n, 3))
    for i, base in enumerate(kinds):
        r0, c0 = (i // 4) * cell, (i % 4) * cell
        sl = (slice(r0, r0 + cell), slice(c0, c0 + cell))
        shade = 0.8 + 0.2 * (broad[sl] - 0.5) + 0.15 * (speck[sl] - 0.5)
        out[sl] = colour(base, shade)
    save("produce_albedo.png", out)
    save_orm("produce_orm.png", np.ones((n, n)), np.clip(0.45 + 0.2 * speck, 0, 1))


def lantern() -> None:
    """The paper lanterns: the paper on the left three quarters (ribs across it, a painted band
    and a pattern of rings), the lacquered wooden caps and the tassel on the right quarter. The
    emissive map is the paper only, brighter between the ribs where it is thinnest."""
    w, h = 512, 256
    v, u = np.mgrid[0:h, 0:w].astype(np.float64)
    paper_w = 384
    t = v / h
    ribs = 0.5 + 0.5 * np.cos(t * math.tau * 9.0)
    ribs = ribs ** 8
    fibre = spectral(h, 3501, 0.7, low=30, aspect=w / h)
    band = ((t > 0.42) & (t < 0.58)).astype(np.float64)
    img = Image.new("L", (paper_w, h), 0)
    d = ImageDraw.Draw(img)
    for k in range(6):
        cx = paper_w * (k + 0.5) / 6
        for r in (18, 11, 5):
            d.ellipse([cx - r, h * 0.5 - r, cx + r, h * 0.5 + r], outline=255, width=2)
    motif = np.zeros((h, w))
    motif[:, :paper_w] = from_image(img.filter(ImageFilter.GaussianBlur(0.6)))
    paper = (u < paper_w).astype(np.float64)
    shade = 0.9 + 0.08 * (fibre - 0.5) - 0.35 * ribs - 0.25 * band * 0.6 - 0.35 * motif
    albedo = colour((0.85, 0.8, 0.68), shade) * paper[..., None] + \
        colour((0.08, 0.02, 0.015), 0.8 + 0.3 * fibre) * (1 - paper[..., None])
    save("lantern_albedo.png", albedo)
    glow = np.clip(1.0 - 0.6 * ribs - 0.35 * band - 0.55 * motif + 0.08 * (fibre - 0.5), 0, 1) * paper
    save("lantern_emissive.png", np.stack([glow] * 3, axis=-1))


def lamp() -> None:
    """The stall lamps and the grills share an atlas: dark enamelled iron on the left half,
    the lamp's bulb (white hot) at the top right and the grill's coals (orange, glowing in
    their cracks) at the bottom right. The emissive map lights the bulb and the coals."""
    n = 256
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    fine = spectral(n, 3601, 0.9, low=20)
    iron = colour((0.03, 0.035, 0.035), 0.9 + 0.2 * fine)
    bulb = colour((0.9, 0.85, 0.7), np.ones((n, n)))
    cracks = spectral(n, 3602, 1.6, low=6, high=60)
    cracks = np.clip(1.0 - np.abs(cracks - 0.5) * 12.0, 0, 1)
    coal = colour((0.03, 0.025, 0.02), 0.8 + 0.4 * fine)
    left = (u < 0.5)[..., None]
    top = (v < 0.5)[..., None]
    albedo = np.where(left, iron, np.where(top, bulb, coal))
    save("lamp_albedo.png", albedo)
    emissive = np.zeros((n, n, 3))
    emissive[(u >= 0.5) & (v < 0.5)] = (1.0, 0.9, 0.7)
    ember = np.stack([cracks * 1.0, cracks * 0.35, cracks * 0.06], axis=-1)
    emissive = np.where(((u >= 0.5) & (v >= 0.5))[..., None], ember, emissive)
    save("lamp_emissive.png", emissive)
    rough = np.where(left[..., 0], 0.45, np.where(top[..., 0], 0.2, 0.95))
    save_orm("lamp_orm.png", np.ones((n, n)), rough)


# ----- the signs ----------------------------------------------------------------------------------


def signs() -> None:
    """Six signboards, painted for the sample: a lacquered board, a gilt border and a picture
    of what the stall sells. Each is 512 x 256 (the board is 1.4 by 0.7 metres)."""
    w, h = 512, 256
    grain = spectral(h, 3701, 1.0, low=10, aspect=w / h)

    def board(bg: tuple[int, int, int]) -> tuple[Image.Image, ImageDraw.ImageDraw]:
        img = Image.new("RGB", (w, h), bg)
        d = ImageDraw.Draw(img)
        d.rounded_rectangle([10, 10, w - 10, h - 10], radius=26, outline=(196, 156, 64), width=9)
        d.rounded_rectangle([26, 26, w - 26, h - 26], radius=18, outline=(120, 90, 36), width=3)
        return img, d

    cream = (236, 222, 190)
    ink = (36, 22, 16)

    def finish(name: str, img: Image.Image) -> None:
        a = from_image(img)
        a = a * (0.92 + 0.12 * (grain[..., None] - 0.5))
        save(f"sign_{name}_albedo.png", np.clip(a, 0, 1))

    # Noodles: a bowl with chopsticks and steam.
    img, d = board((120, 22, 18))
    d.pieslice([150, 70, 362, 250], 0, 180, fill=cream)
    d.rectangle([150, 156, 362, 162], fill=(196, 156, 64))
    for k in range(5):
        d.arc([180 + k * 25, 120, 260 + k * 25, 180], 200, 340, fill=ink, width=4)
    d.line([(330, 60), (240, 150)], fill=(196, 156, 64), width=8)
    d.line([(352, 70), (262, 156)], fill=(196, 156, 64), width=8)
    for k in range(3):
        x = 200 + k * 50
        d.arc([x, 38, x + 30, 90], 90, 270, fill=cream, width=5)
    finish("noodles", img)

    # Fish.
    img, d = board((18, 62, 92))
    d.ellipse([130, 90, 360, 180], fill=cream)
    d.polygon([(350, 135), (420, 85), (420, 185)], fill=cream)
    d.ellipse([170, 118, 192, 140], fill=ink)
    for k in range(4):
        d.arc([210 + k * 30, 100, 260 + k * 30, 170], 300, 60, fill=(150, 170, 180), width=3)
    finish("fish", img)

    # Tea: a pot and a cup.
    img, d = board((40, 72, 34))
    d.ellipse([150, 90, 300, 210], fill=cream)
    d.rectangle([200, 74, 250, 96], fill=cream)
    d.polygon([(290, 140), (350, 100), (356, 112), (300, 160)], fill=cream)
    d.arc([110, 110, 170, 180], 90, 270, fill=cream, width=10)
    d.pieslice([320, 150, 400, 220], 0, 180, fill=cream)
    finish("tea", img)

    # Fruit: three apples and a leaf.
    img, d = board((112, 70, 14))
    for k, x in enumerate((170, 250, 330)):
        y = 150 + (20 if k == 1 else 0)
        d.ellipse([x - 48, y - 44, x + 48, y + 48], fill=(200, 40, 30) if k != 1 else (230, 170, 40))
        d.line([(x, y - 44), (x + 6, y - 66)], fill=ink, width=5)
    d.ellipse([340, 70, 390, 100], fill=(70, 130, 40))
    finish("fruit", img)

    # Lanterns.
    img, d = board((90, 20, 60))
    for k, x in enumerate((180, 256, 332)):
        y = 140 + (k % 2) * 12
        d.line([(x, 40), (x, y - 50)], fill=(196, 156, 64), width=3)
        d.ellipse([x - 34, y - 50, x + 34, y + 50], fill=(230, 120, 40) if k != 1 else (240, 200, 90))
        d.rectangle([x - 16, y - 58, x + 16, y - 46], fill=ink)
        d.rectangle([x - 16, y + 46, x + 16, y + 58], fill=ink)
        for r in range(1, 4):
            d.arc([x - 34, y - 50 + r * 25 - 6, x + 34, y - 50 + r * 25 + 6], 0, 180, fill=(150, 60, 20), width=2)
    finish("lanterns", img)

    # Spices: a jar and a scoop with a heap.
    img, d = board((140, 80, 10))
    d.rounded_rectangle([160, 80, 260, 210], radius=16, fill=cream)
    d.rectangle([170, 62, 250, 84], fill=ink)
    d.rectangle([170, 130, 250, 160], fill=(170, 60, 20))
    d.pieslice([280, 150, 400, 250], 180, 360, fill=(200, 90, 20))
    d.line([(300, 140), (380, 110)], fill=cream, width=7)
    finish("spices", img)


ALL = (cobbles, stall_wood, pine, awnings, produce, lantern, lamp, signs)


def main() -> None:
    which = set(sys.argv[1:])
    for job in ALL:
        if not which or job.__name__ in which:
            job()


if __name__ == "__main__":
    main()
