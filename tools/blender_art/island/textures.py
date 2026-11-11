"""The island's textures, painted by arithmetic.

Every map the island names is written here from fixed seeds: the four ground layers the terrain
splats (each an albedo whose alpha is the height the layers blend by, a normal map and an
occlusion-roughness-metallic map), the rock of the boulders and cliffs, the weathered wood of
the jetty and the driftwood, the lighthouse's whitewash and the ruins' masonry, and the atlases
the palms, the bushes and the grass wear. Nothing is downloaded, scanned or photographed (Phase
71's plan named CC0 scanned materials for the ground; the owner ruled out downloads, so they are
procedural instead), and running this again on the pinned versions writes the same bytes.

    python tools/blender_art/island/textures.py [name ...]

The noise, normal and cavity helpers are the villa's (`tools/blender_art/villa/textures.py`),
loaded from there so both samples paint with the same arithmetic. Normal maps are glTF's way up.

The foliage atlases go to `tools/blender_art/island/export/` rather than the sample: Blender
embeds them in the foliage models (a foliage layer wears its glTF's own material), and only the
models are committed.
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
OUT = ROOT / "samples" / "terrain_assets" / "textures"
ATLAS_OUT = HERE / "export" / "atlas"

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


def save(folder: Path, name: str, data: np.ndarray, mode: str) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    Image.fromarray(to_u8(data), mode).save(folder / name, optimize=False, compress_level=9)
    print(f"wrote {name} ({(folder / name).stat().st_size // 1024} KiB)")


def save_rgb(name: str, rgb: np.ndarray) -> None:
    save(OUT, name, rgb, "RGB")


def save_rgba(name: str, rgba: np.ndarray, folder: Path = OUT) -> None:
    save(folder, name, rgba, "RGBA")


def save_orm(name: str, occlusion: np.ndarray, roughness: np.ndarray, metallic: float = 0.0) -> None:
    save_rgb(name, np.stack([occlusion, roughness, np.full_like(roughness, metallic)], axis=-1))


def norm01(a: np.ndarray) -> np.ndarray:
    return (a - a.min()) / max(a.max() - a.min(), 1e-9)


def ground(name: str, albedo: np.ndarray, height: np.ndarray, strength: float,
           rough: np.ndarray, occlusion: np.ndarray) -> None:
    """A splat layer: albedo with the blend height in alpha, normal and ORM."""
    rgba = np.concatenate([albedo, (0.24 + 0.76 * norm01(height))[..., None]], axis=-1)
    save_rgba(f"ground_{name}.png", rgba)
    save_rgb(f"ground_{name}_normal.png", normal_map(height, strength))
    save_orm(f"ground_{name}_orm.png", occlusion, rough)


# ----- the ground layers (6, 5, 4 and 8 metres a repeat) ----------------------------------------


def sand() -> None:
    """Coral sand: pale and warm, wind ripples running across it, flecks of shell and the odd
    dark grain."""
    n = 512
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    warp = spectral(n, 1201, 2.4, low=1, high=6)
    ripples = 0.5 + 0.5 * np.sin((v * 22.0 + u * 3.0 + warp * 5.0) * math.tau)
    # The wind's ripples come and go: strong in patches, gone between them.
    patchy = np.clip((spectral(n, 1206, 2.2, low=1, high=6) - 0.35) * 2.5, 0.0, 1.0)
    ripples = ripples ** 1.6 * patchy
    broad = spectral(n, 1202, 2.0, low=1, high=12)
    grain = spectral(n, 1203, 0.4, low=80)
    flecks = (rng(1204).random((n, n)) > 0.994).astype(np.float64)
    flecks = np.clip(blur_periodic(flecks, 0.7) * 4.0, 0.0, 1.0)
    dark = (rng(1205).random((n, n)) > 0.996).astype(np.float64)
    dark = np.clip(blur_periodic(dark, 0.6) * 4.0, 0.0, 1.0)
    height = 0.35 * ripples * (0.6 + 0.4 * broad) + 0.3 * grain + 0.25 * broad
    shade = 0.86 + 0.1 * (broad - 0.5) + 0.12 * (grain - 0.5) + 0.025 * ripples + 0.18 * flecks - 0.4 * dark
    albedo = colour((0.72, 0.62, 0.45), shade)
    rough = np.clip(0.9 - 0.06 * ripples + 0.05 * (grain - 0.5), 0.0, 1.0)
    ground("sand", albedo, height, 1.8, rough, cavity(height, 2.0) * 0.3 + 0.7)


def grass() -> None:
    """Coastal turf: short blades in clumps, yellower where it dries, with bare patches."""
    n = 512
    broad = spectral(n, 1301, 2.2, low=1, high=8)
    clumps = spectral(n, 1302, 1.5, low=6, high=60)
    blades = spectral(n, 1303, 0.5, low=70)
    streaks = blur_periodic(np.repeat(spectral(n, 1304, 0.8, low=40)[::4, :], 4, axis=0), 0.8)
    dry = np.clip((spectral(n, 1305, 2.0, low=1, high=8) - 0.55) * 3.0, 0.0, 1.0)
    bare = np.clip((spectral(n, 1306, 1.8, low=2, high=16) - 0.8) * 4.0, 0.0, 1.0) * 0.7
    shade = 0.72 + 0.2 * (clumps - 0.5) + 0.22 * (blades - 0.5) + 0.1 * (streaks - 0.5) + 0.1 * (broad - 0.5)
    green = colour((0.11, 0.2, 0.05), shade)
    straw = colour((0.32, 0.27, 0.12), shade)
    soil = colour((0.2, 0.15, 0.09), 0.8 + 0.3 * (blades - 0.5))
    albedo = green * (1 - dry[..., None]) + straw * dry[..., None]
    albedo = albedo * (1 - bare[..., None]) + soil * bare[..., None]
    height = 0.5 * blades + 0.3 * clumps + 0.2 * streaks - 0.3 * bare
    rough = np.clip(0.88 + 0.06 * (blades - 0.5) + 0.04 * bare, 0.0, 1.0)
    ground("grass", albedo, height, 5.0, rough, cavity(height, 2.0) * 0.45 + 0.55)


def pebbles(n: int, seed: int, count: int, rmin: float, rmax: float) -> tuple[np.ndarray, np.ndarray]:
    """Rounded stones scattered over a tile (drawn wrapping at the edges): a height and a tone
    per stone."""
    img = Image.new("L", (n, n), 0)
    tone_img = Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(img)
    dt = ImageDraw.Draw(tone_img)
    r = rng(seed)
    xs = r.random(count) * n
    ys = r.random(count) * n
    rs = rmin + (rmax - rmin) * r.random(count) ** 2
    tones = r.random(count)
    for x, y, rad, tone in zip(xs, ys, rs, tones):
        squash = 0.7 + 0.3 * tone
        for ox in (-n, 0, n):
            for oy in (-n, 0, n):
                box = [x + ox - rad, y + oy - rad * squash, x + ox + rad, y + oy + rad * squash]
                d.ellipse(box, fill=255)
                dt.ellipse(box, fill=int(40 + 215 * tone))
    stones = np.asarray(img.filter(ImageFilter.GaussianBlur(1.2))).astype(np.float64) / 255.0
    tone = np.asarray(tone_img).astype(np.float64) / 255.0
    return stones, tone


def dirt() -> None:
    """The gravelly earth of the steeper slopes: packed brown soil with stones in it."""
    n = 512
    broad = spectral(n, 1401, 2.0, low=1, high=12)
    fine = spectral(n, 1402, 0.8, low=40)
    stones, tone = pebbles(n, 1403, 700, 2.0, 7.0)
    cracks = spectral(n, 1404, 1.6, low=4, high=60)
    cracks = np.clip(1.0 - np.abs(cracks - 0.5) * 30.0, 0.0, 1.0) * 0.5
    height = 0.35 * broad + 0.2 * fine + 0.6 * stones - 0.3 * cracks
    shade = 0.78 + 0.12 * (broad - 0.5) + 0.12 * (fine - 0.5) - 0.25 * cracks
    soil = colour((0.25, 0.18, 0.11), shade)
    stone = colour((0.3, 0.27, 0.23), 0.55 + 0.4 * tone)
    albedo = soil * (1 - stones[..., None]) + stone * stones[..., None]
    rough = np.clip(0.92 - 0.12 * stones, 0.0, 1.0)
    ground("dirt", albedo, height, 4.0, rough, cavity(height, 3.0) * 0.5 + 0.5)


def rock_field(n: int, seed: int) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Weathered volcanic rock: strata running across, cracks, pits and lichen. Height, shade
    and lichen cover."""
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    warp = spectral(n, seed, 2.4, low=1, high=5)
    strata = 0.5 + 0.5 * np.sin((v * 7.0 + warp * 1.8) * math.tau)
    broad = spectral(n, seed + 1, 2.1, low=1, high=16)
    grain = spectral(n, seed + 2, 1.0, low=24)
    cracks = spectral(n, seed + 3, 1.7, low=3, high=50)
    cracks = np.clip(1.0 - np.abs(cracks - 0.5) * 26.0, 0.0, 1.0)
    pits = (rng(seed + 4).random((n, n)) > 0.993).astype(np.float64)
    pits = np.clip(blur_periodic(pits, 1.5) * 6.0, 0.0, 1.0)
    lichen = np.clip((spectral(n, seed + 5, 1.9, low=2, high=30) - 0.62) * 5.0, 0.0, 1.0)
    height = norm01(0.45 * broad + 0.25 * strata + 0.2 * grain - 0.5 * cracks - 0.4 * pits)
    shade = 0.8 + 0.18 * (broad - 0.5) + 0.1 * (strata - 0.5) + 0.12 * (grain - 0.5) - 0.45 * cracks - 0.3 * pits
    return height, shade, lichen


def rock() -> None:
    """The splat layer for cliffs and the cap: the props' rock at the terrain's scale."""
    n = 512
    height, shade, lichen = rock_field(n, 1501)
    albedo = colour((0.3, 0.28, 0.26), shade)
    albedo = albedo * (1 - 0.6 * lichen[..., None]) + colour((0.42, 0.4, 0.28), shade)[..., :] * 0.6 * lichen[..., None]
    rough = np.clip(0.86 + 0.08 * lichen - 0.06 * (height - 0.5), 0.0, 1.0)
    ground("rock", albedo, height, 6.0, rough, cavity(height, 4.0) * 0.6 + 0.4)


# ----- the props ----------------------------------------------------------------------------------


def boulder_rock() -> None:
    """The boulders, the beach rocks and the cliffs (two metres a repeat)."""
    n = 1024
    height, shade, lichen = rock_field(n, 1601)
    salt = np.clip((spectral(n, 1607, 1.4, low=4, high=80) - 0.7) * 4.0, 0.0, 1.0)
    base = colour((0.27, 0.25, 0.235), shade)
    moss = colour((0.36, 0.36, 0.2), 0.7 + 0.5 * shade)
    albedo = base * (1 - 0.7 * lichen[..., None]) + moss * 0.7 * lichen[..., None]
    albedo = albedo * (1 - 0.35 * salt[..., None]) + colour((0.6, 0.58, 0.54), shade) * 0.35 * salt[..., None]
    save_rgb("rock_albedo.png", albedo)
    save_rgb("rock_normal.png", normal_map(height, 7.0))
    rough = np.clip(0.84 + 0.1 * lichen - 0.08 * (height - 0.5), 0.0, 1.0)
    save_orm("rock_orm.png", cavity(height, 4.0) * 0.55 + 0.45, rough)


def weathered_wood() -> None:
    """Sun-bleached, salt-greyed boards: the jetty's planks and piles, and the driftwood. Grain
    runs up the image; a repeat is a metre."""
    n = 512
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    warp = spectral(n, 1701, 2.4, low=1, high=6)
    rings = np.sin((u * 26.0 + warp * 2.0) * math.tau)
    streak = blur_periodic(np.repeat(spectral(n, 1702, 0.9, low=8)[::32, :], 32, axis=0), 1.5)
    checks = spectral(n, 1703, 1.6, low=6, high=60)
    checks = np.clip(1.0 - np.abs(checks - 0.5) * 40.0, 0.0, 1.0) * np.clip((streak - 0.4) * 4, 0, 1)
    knots = (rng(1704).random((n, n)) > 0.99985).astype(np.float64)
    knots = np.clip(blur_periodic(knots, 5.0) * 120.0, 0.0, 1.0)
    height = 0.5 + 0.18 * rings + 0.25 * (streak - 0.5) - 0.5 * checks - 0.2 * knots
    shade = 0.82 + 0.1 * rings + 0.16 * (streak - 0.5) - 0.4 * checks - 0.3 * knots
    grey = colour((0.36, 0.34, 0.31), shade)
    brown = colour((0.3, 0.22, 0.14), shade)
    weather = np.clip(spectral(n, 1705, 2.0, low=1, high=8) * 1.4 - 0.2, 0.0, 1.0)
    albedo = grey * weather[..., None] + brown * (1 - weather[..., None])
    save_rgb("wood_albedo.png", albedo)
    save_rgb("wood_normal.png", normal_map(height, 2.5))
    rough = np.clip(0.82 + 0.1 * (streak - 0.5) + 0.1 * checks, 0.0, 1.0)
    save_orm("wood_orm.png", cavity(height, 2.0) * 0.4 + 0.6, rough)


def whitewash() -> None:
    """The lighthouse tower: lime wash over rendered stone, flaking where the weather hits it,
    and stained below; a repeat is two metres."""
    n = 512
    broad = spectral(n, 1801, 2.2, low=1, high=10)
    fine = spectral(n, 1802, 1.0, low=30)
    flake = np.clip((spectral(n, 1803, 1.6, low=4, high=60) - 0.7) * 6.0, 0.0, 1.0)
    v = np.mgrid[0:n, 0:n][0].astype(np.float64) / n
    stain = np.clip(blur_periodic(np.repeat(spectral(n, 1804, 1.0, low=6)[::64, :], 64, axis=0), 6.0), 0, 1)
    height = 0.6 * broad + 0.3 * fine - 0.4 * flake
    shade = 0.92 + 0.06 * (broad - 0.5) + 0.05 * (fine - 0.5) - 0.12 * stain * (0.4 + 0.6 * v)
    wash = colour((0.78, 0.76, 0.7), shade)
    stone = colour((0.42, 0.38, 0.33), 0.8 + 0.3 * fine)
    albedo = wash * (1 - flake[..., None]) + stone * flake[..., None]
    save_rgb("whitewash_albedo.png", albedo)
    save_rgb("whitewash_normal.png", normal_map(height, 2.0))
    save_orm("whitewash_orm.png", cavity(height, 3.0) * 0.4 + 0.6, np.clip(0.9 - 0.1 * flake, 0, 1))


def masonry() -> None:
    """The ruins: rough-cut stone blocks in courses with deep, crumbling joints; a repeat is two
    metres, eight courses."""
    n = 512
    courses = 8
    img = Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(img)
    tone = np.zeros((n, n))
    r = rng(1901)
    ch = n / courses
    for row in range(courses):
        x = -r.random() * 80.0
        while x < n:
            w = 50 + r.random() * 70
            t = 120 + int(r.random() * 135)
            for ox in (-n, 0, n):
                box = [x + ox + 3, row * ch + 3, x + ox + w - 3, (row + 1) * ch - 3]
                d.rounded_rectangle(box, radius=7, fill=t)
            x += w
    blocks = np.asarray(img.filter(ImageFilter.GaussianBlur(1.5))).astype(np.float64) / 255.0
    mask = (blocks > 0.05).astype(np.float64)
    tone = blocks / np.maximum(blocks.max(), 1e-6)
    height_r, shade_r, lichen = rock_field(n, 1902)
    height = 0.6 * mask + 0.25 * height_r * mask + 0.05 * (1 - mask) * height_r
    shade = (0.75 + 0.3 * (tone - 0.6)) * mask + 0.45 * (1 - mask) + 0.15 * (shade_r - 0.8)
    stone = colour((0.46, 0.42, 0.36), shade)
    moss = colour((0.28, 0.32, 0.14), 0.6 + 0.4 * shade_r)
    albedo = stone * (1 - 0.5 * lichen[..., None]) + moss * 0.5 * lichen[..., None]
    save_rgb("masonry_albedo.png", albedo)
    save_rgb("masonry_normal.png", normal_map(height, 6.0))
    save_orm("masonry_orm.png", cavity(height, 4.0) * 0.6 + 0.4, np.clip(0.88 + 0.06 * lichen, 0, 1))


def iron() -> None:
    """The lantern room's painted iron, rusting: dark green paint over red-brown rust."""
    n = 256
    rust = np.clip((spectral(n, 2001, 1.6, low=2, high=40) - 0.55) * 4.0, 0.0, 1.0)
    fine = spectral(n, 2002, 0.8, low=30)
    paint = colour((0.06, 0.1, 0.08), 0.9 + 0.2 * (fine - 0.5))
    rusty = colour((0.22, 0.09, 0.04), 0.8 + 0.4 * fine)
    albedo = paint * (1 - rust[..., None]) + rusty * rust[..., None]
    save_rgb("iron_albedo.png", albedo)
    rough = np.clip(0.5 + 0.4 * rust, 0.0, 1.0)
    # Paint and rust are both dielectrics: the blue (metallic) channel is empty.
    save_orm("iron_orm.png", np.ones_like(rough), rough)


# ----- the foliage atlases (embedded in the foliage models) ------------------------------------------


def smaller(rgba: np.ndarray, stem: str, sizes: tuple[int, ...]) -> None:
    """The coarser levels' copies of an atlas: each level carries its own (a foliage layer wears
    each file's own material), so the far ones carry less."""
    img = Image.fromarray(to_u8(rgba), "RGBA")
    for size in sizes:
        small = img.resize((size, size * img.height // img.width), Image.LANCZOS)
        ATLAS_OUT.mkdir(parents=True, exist_ok=True)
        small.save(ATLAS_OUT / f"{stem}_{size}.png", optimize=False, compress_level=9)
        print(f"wrote {stem}_{size}.png")


def palm_atlas() -> None:
    """The palm: bark on the left quarter (the trunk's rings run across it), a frond on the
    rest -- a midrib up the middle with leaflets either side, cut out by the alpha."""
    w, h = 512, 512
    out = np.zeros((h, w, 4))
    # Bark: a quarter of the width, rings of old leaf scars.
    bw = 128
    v, u = np.mgrid[0:h, 0:bw].astype(np.float64)
    warp = spectral(h, 2101, 2.0, low=1, high=6)[:, :bw]
    rings = 0.5 + 0.5 * np.sin((v / h * 24.0 + warp * 0.6) * math.tau)
    rings = rings ** 3
    fibre = spectral(h, 2102, 0.8, low=30)[:, :bw]
    shade = 0.7 + 0.25 * (fibre - 0.5) - 0.35 * rings
    out[:, :bw, :3] = colour((0.3, 0.24, 0.17), shade)
    out[:, :bw, 3] = 1.0
    # Frond: the midrib runs up the middle of the remaining 384 x 512 (the frond's base at the
    # bottom of the image), leaflets angled up and out from it.
    fw = w - bw
    leaf = Image.new("L", (fw, h), 0)
    tone = Image.new("L", (fw, h), 0)
    d = ImageDraw.Draw(leaf)
    dt = ImageDraw.Draw(tone)
    r = rng(2103)
    cx = fw / 2
    for i in range(46):
        t = (i + 0.5) / 46
        y = h * (1.0 - 0.05 - 0.92 * t)
        length = fw * 0.48 * math.sin(math.pi * (0.12 + 0.82 * t)) * (0.9 + 0.2 * r.random())
        width = 7.0 * (1.0 - 0.5 * t)
        droop = 0.55 + 0.25 * t
        shade_i = int(150 + 100 * r.random())
        for side in (-1, 1):
            tipx = cx + side * length
            tipy = y - length * droop * 0.55
            pts = [(cx, y - width), (cx + side * length * 0.5, y - length * droop * 0.3 - width),
                   (tipx, tipy), (cx + side * length * 0.5, y - length * droop * 0.3 + width * 0.6),
                   (cx, y + width)]
            d.polygon(pts, fill=255)
            dt.polygon(pts, fill=shade_i)
    d.line([(cx, h), (cx, h * 0.03)], fill=255, width=7)
    dt.line([(cx, h), (cx, h * 0.03)], fill=110, width=7)
    alpha = np.asarray(leaf.filter(ImageFilter.GaussianBlur(0.7))).astype(np.float64) / 255.0
    tn = np.asarray(tone.filter(ImageFilter.GaussianBlur(0.7))).astype(np.float64) / 255.0
    vein = spectral(h, 2104, 0.9, low=20)[:, :fw]
    yy = np.mgrid[0:h, 0:fw][0].astype(np.float64) / h
    shade = 0.55 + 0.45 * tn + 0.15 * (vein - 0.5)
    green = colour((0.1, 0.2, 0.05), shade)
    yellow = colour((0.3, 0.28, 0.08), shade)
    dryness = np.clip((yy - 0.75) * 3.0, 0, 1) * 0.6
    rgb = green * (1 - dryness[..., None]) + yellow * dryness[..., None]
    out[:, bw:, :3] = rgb
    out[:, bw:, 3] = np.clip((alpha - 0.35) * 4.0, 0.0, 1.0)
    save_rgba("palm_atlas.png", out, ATLAS_OUT)
    smaller(out, "palm_atlas", (256, 128))


def bush_atlas() -> None:
    """A sea-grape bush's leaves: round, leathery, crowded on a card, cut out by the alpha."""
    n = 256
    leaf = Image.new("L", (n, n), 0)
    tone = Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(leaf)
    dt = ImageDraw.Draw(tone)
    r = rng(2201)
    for _ in range(70):
        x, y = 20 + r.random() * (n - 40), 20 + r.random() * (n - 40)
        rad = 12 + 14 * r.random()
        t = int(120 + 135 * r.random())
        box = [x - rad, y - rad * 0.85, x + rad, y + rad * 0.85]
        d.ellipse(box, fill=255)
        dt.ellipse(box, fill=t)
        dt.line([(x, y + rad * 0.8), (x, y - rad * 0.6)], fill=max(t - 70, 0), width=2)
    alpha = np.asarray(leaf.filter(ImageFilter.GaussianBlur(0.8))).astype(np.float64) / 255.0
    yy, xx = np.mgrid[0:n, 0:n].astype(np.float64) / n
    edge = np.clip(1.0 - (np.hypot(xx - 0.5, yy - 0.5) - 0.38) * 8.0, 0, 1)
    alpha = alpha * edge
    tn = np.asarray(tone.filter(ImageFilter.GaussianBlur(0.6))).astype(np.float64) / 255.0
    rgb = colour((0.09, 0.17, 0.05), 0.5 + 0.5 * tn)
    red = np.clip((spectral(n, 2202, 1.6, low=2, high=20) - 0.7) * 4.0, 0, 1) * 0.5
    rgb = rgb * (1 - red[..., None]) + colour((0.32, 0.1, 0.04), 0.5 + 0.5 * tn) * red[..., None]
    out = np.concatenate([rgb, np.clip((alpha - 0.35) * 4.0, 0.0, 1.0)[..., None]], axis=-1)
    save_rgba("bush_atlas.png", out, ATLAS_OUT)
    smaller(out, "bush_atlas", (128,))


def grass_blade() -> None:
    """The grass tufts' blades: a strip, dark at the root and paling to a dry tip; the blades
    are cut in the mesh, so the alpha is full."""
    w, h = 32, 128
    v = np.mgrid[0:h, 0:w][0].astype(np.float64) / h
    u = np.mgrid[0:h, 0:w][1].astype(np.float64) / w
    tip = 1.0 - v
    shade = 0.5 + 0.5 * tip + 0.08 * np.sin(u * math.tau * 3)
    green = colour((0.12, 0.22, 0.05), shade)
    straw = colour((0.36, 0.32, 0.14), shade)
    dry = np.clip((tip - 0.65) * 2.5, 0, 1)
    rgb = green * (1 - dry[..., None]) + straw * dry[..., None]
    rgb[:, w // 2:] = rgb[:, w // 2:] * 0.92
    out = np.concatenate([rgb, np.ones((h, w, 1))], axis=-1)
    save_rgba("grass_blade.png", out, ATLAS_OUT)


ALL = (sand, grass, dirt, rock, boulder_rock, weathered_wood, whitewash, masonry, iron,
       palm_atlas, bush_atlas, grass_blade)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    which = set(sys.argv[1:])
    for job in ALL:
        if not which or job.__name__ in which:
            job()


if __name__ == "__main__":
    main()
