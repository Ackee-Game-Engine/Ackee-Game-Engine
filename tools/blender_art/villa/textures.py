"""The villa's textures, painted by arithmetic.

Every map the villa's materials name is written here, into `samples/villa_assets/textures/`,
from fixed seeds: nothing is downloaded, scanned or photographed, and running it again on the
pinned versions (see README.md) writes the same bytes.

    python -I tools/blender_art/villa/textures.py

Noise is spectral: white noise from NumPy's PCG64 with a fixed seed, shaped by a 1/f filter in
the frequency domain and transformed back. That makes every map tile seamlessly, which is what
a wall twenty-four metres long needs from a texture one metre square.

Normal maps are OpenGL (glTF's) way up: +X right, +Y towards the top of the image.
"""

from __future__ import annotations

import math
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "samples" / "villa_assets" / "textures"


# ----- noise ------------------------------------------------------------------------------------


def rng(seed: int) -> np.random.Generator:
    return np.random.Generator(np.random.PCG64(seed))


def spectral(size: int, seed: int, beta: float, low: float = 1.0, high: float | None = None,
             aspect: float = 1.0) -> np.ndarray:
    """Tileable noise, normalised to [0, 1]: white noise filtered by 1/f^beta between the
    `low` and `high` frequencies (in cycles across the image's height). `aspect` is the
    width over the height."""
    h, w = size, int(round(size * aspect))
    white = rng(seed).standard_normal((h, w))
    spectrum = np.fft.fft2(white)
    fy = np.fft.fftfreq(h)[:, None] * h
    fx = np.fft.fftfreq(w)[None, :] * h
    f = np.sqrt(fx * fx + fy * fy)
    f[0, 0] = 1.0
    filt = 1.0 / np.power(f, beta)
    filt[f < low] = 0.0
    if high is not None:
        filt[f > high] = 0.0
    filt[0, 0] = 0.0
    out = np.real(np.fft.ifft2(spectrum * filt))
    out -= out.min()
    peak = out.max()
    return out / peak if peak > 0 else out


def blur_periodic(a: np.ndarray, radius: float) -> np.ndarray:
    """A Gaussian blur that wraps at the edges, done in the frequency domain."""
    h, w = a.shape
    fy = np.fft.fftfreq(h)[:, None]
    fx = np.fft.fftfreq(w)[None, :]
    sigma = radius
    g = np.exp(-2.0 * (math.pi ** 2) * (sigma ** 2) * (fx * fx + fy * fy))
    return np.real(np.fft.ifft2(np.fft.fft2(a) * g))


def normal_map(height: np.ndarray, strength: float) -> np.ndarray:
    """A tangent-space normal map from a height field in [0, 1], wrapping at the edges."""
    dx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
    dy = (np.roll(height, 1, axis=0) - np.roll(height, -1, axis=0)) * 0.5
    nx = -dx * strength
    ny = -dy * strength
    nz = np.ones_like(height)
    length = np.sqrt(nx * nx + ny * ny + nz * nz)
    n = np.stack([nx / length, ny / length, nz / length], axis=-1)
    return n * 0.5 + 0.5


def cavity(height: np.ndarray, radius: float) -> np.ndarray:
    """Ambient occlusion as a cavity term: how far a texel sits below its blurred surroundings."""
    around = blur_periodic(height, radius)
    occ = 1.0 - np.clip((around - height) * 6.0, 0.0, 1.0)
    return np.clip(occ, 0.0, 1.0)


def to_u8(a: np.ndarray) -> np.ndarray:
    return np.clip(np.round(a * 255.0), 0, 255).astype(np.uint8)


def srgb(linear: np.ndarray) -> np.ndarray:
    a = np.clip(linear, 0.0, 1.0)
    return np.where(a <= 0.0031308, a * 12.92, 1.055 * np.power(a, 1.0 / 2.4) - 0.055)


def colour(base: tuple[float, float, float], shade: np.ndarray) -> np.ndarray:
    """A linear colour scaled per texel by `shade`, written as sRGB."""
    rgb = np.stack([shade * base[0], shade * base[1], shade * base[2]], axis=-1)
    return srgb(rgb)


def save_rgb(name: str, rgb: np.ndarray) -> None:
    Image.fromarray(to_u8(rgb), "RGB").save(OUT / name, optimize=False, compress_level=9)
    print(f"wrote {name} ({(OUT / name).stat().st_size // 1024} KiB)")


def save_orm(name: str, occlusion: np.ndarray, roughness: np.ndarray,
             metallic: float = 0.0) -> None:
    orm = np.stack([occlusion, roughness, np.full_like(roughness, metallic)], axis=-1)
    save_rgb(name, orm)


# ----- the materials ----------------------------------------------------------------------------


def stone() -> None:
    """Pietra di Vicenza: a soft, pale, warm limestone with fine pores and the odd fossil
    fleck, which is what Palladio's columns, cornices and steps are cut from."""
    n = 1024
    broad = spectral(n, 101, 2.2, low=1, high=24)
    grain = spectral(n, 102, 1.2, low=16)
    pores = rng(103).random((n, n))
    pores = (pores > 0.9975).astype(np.float64)
    pores = np.clip(blur_periodic(pores, 1.4) * 9.0, 0.0, 1.0)
    veins = spectral(n, 104, 1.8, low=2, high=40)
    veins = np.clip(1.0 - np.abs(veins - 0.5) * 22.0, 0.0, 1.0) * 0.35
    height = 0.55 * broad + 0.35 * grain - 0.55 * pores - 0.1 * veins
    height = (height - height.min()) / (height.max() - height.min())
    shade = 0.9 + 0.14 * (broad - 0.5) + 0.08 * (grain - 0.5) - 0.28 * pores - 0.12 * veins
    save_rgb("stone_albedo.png", colour((0.70, 0.64, 0.52), shade))
    save_rgb("stone_normal.png", normal_map(height, 3.0))
    rough = np.clip(0.72 + 0.12 * (grain - 0.5) + 0.15 * pores, 0.0, 1.0)
    save_orm("stone_orm.png", cavity(height, 3.0) * 0.4 + 0.6, rough)


def plaster() -> None:
    """Marmorino: lime render over the brick, warm white, mottled where it dried unevenly and
    marked by the trowel."""
    n = 512
    mottle = spectral(n, 201, 2.4, low=1, high=12)
    fine = spectral(n, 202, 1.0, low=24)
    strokes = spectral(n, 203, 2.0, low=1, high=10, aspect=1)
    strokes = np.roll(strokes, 0, axis=0)
    # The trowel drags the render sideways, so its marks are long horizontally.
    trowel = blur_periodic(spectral(n, 204, 1.5, low=4), 1.0)
    trowel = np.repeat(trowel[:, ::8], 8, axis=1)
    trowel = blur_periodic(trowel, 3.0)
    height = 0.45 * mottle + 0.2 * fine + 0.35 * trowel
    height = (height - height.min()) / (height.max() - height.min())
    shade = 0.93 + 0.08 * (mottle - 0.5) + 0.04 * (fine - 0.5) + 0.03 * (strokes - 0.5)
    save_rgb("plaster_albedo.png", colour((0.80, 0.74, 0.62), shade))
    save_rgb("plaster_normal.png", normal_map(height, 1.6))
    rough = np.clip(0.86 + 0.06 * (fine - 0.5) - 0.08 * trowel, 0.0, 1.0)
    save_orm("plaster_orm.png", cavity(height, 4.0) * 0.3 + 0.7, rough)


def roof_tiles() -> None:
    """Coppi: half-round terracotta tiles laid in courses, two metres of roof in the image,
    ten channels across and five courses down, each tile a little different from the next."""
    n = 1024
    cols, rows = 10, 5
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    cu = u * cols
    rv = v * rows
    col = np.floor(cu)
    fu = cu - col
    # Alternate channels are laid concave and convex, which is how coppi go together.
    row = np.floor(rv + 0.5 * (col % 2))
    fv = (rv + 0.5 * (col % 2)) - row
    profile = np.sin(fu * math.pi)
    profile = np.where(col % 2 == 0, profile, 1.0 - profile * 0.6)
    # Each tile's lower end laps over the next course.
    lap = np.clip((fv - 0.82) / 0.18, 0.0, 1.0)
    height = profile * 0.8 + 0.2 * (1.0 - lap) - 0.3 * lap * lap
    tile_id = (col.astype(np.int64) * 7919 + row.astype(np.int64) * 104729) % 9973
    tint_table = rng(301).random(9973)
    tint = tint_table[tile_id]
    grime = spectral(n, 302, 2.0, low=1, high=20)
    fine = spectral(n, 303, 1.0, low=40)
    lichen = np.clip((spectral(n, 304, 2.2, low=2, high=60) - 0.62) * 6.0, 0.0, 1.0)
    height = height + 0.06 * fine
    height = (height - height.min()) / (height.max() - height.min())
    shade = 0.78 + 0.32 * tint + 0.1 * (grime - 0.5) + 0.06 * (fine - 0.5)
    shade = shade * (0.65 + 0.35 * profile)
    terracotta = colour((0.50, 0.21, 0.11), shade)
    lichen_rgb = srgb(np.stack([np.full_like(shade, 0.34), np.full_like(shade, 0.33),
                                np.full_like(shade, 0.22)], axis=-1) * shade[..., None])
    albedo = terracotta * (1.0 - lichen[..., None] * 0.7) + lichen_rgb * lichen[..., None] * 0.7
    save_rgb("roof_albedo.png", albedo)
    save_rgb("roof_normal.png", normal_map(height, 7.0))
    rough = np.clip(0.8 + 0.1 * (fine - 0.5) + 0.1 * lichen, 0.0, 1.0)
    save_orm("roof_orm.png", cavity(height, 6.0) * 0.6 + 0.4, rough)


def terrazzo() -> None:
    """Terrazzo veneziano: marble chips of five colours set in a pink lime binder and polished,
    the floor of the hall and the passages. Two metres in the image."""
    n = 1024
    binder = spectral(n, 401, 2.0, low=1, high=16)
    base = colour((0.62, 0.47, 0.40), 0.95 + 0.1 * (binder - 0.5))
    img = Image.fromarray(to_u8(base), "RGB")
    draw = ImageDraw.Draw(img)
    r = rng(402)
    chips = [
        (236, 228, 214), (198, 92, 70), (214, 170, 110), (120, 116, 112), (40, 36, 34),
        (222, 205, 190),
    ]
    weights = np.array([0.34, 0.2, 0.18, 0.12, 0.06, 0.1])
    count = 5200
    kinds = r.choice(len(chips), size=count, p=weights / weights.sum())
    xs = r.random(count) * n
    ys = r.random(count) * n
    sizes = 2.0 + r.random(count) ** 2.2 * 14.0
    sides = r.integers(4, 8, size=count)
    turns = r.random(count) * math.tau
    for i in range(count):
        pts = []
        for k in range(int(sides[i])):
            a = turns[i] + k * math.tau / sides[i]
            rad = sizes[i] * (0.7 + 0.3 * math.sin(a * 3.0 + i))
            pts.append((xs[i] + math.cos(a) * rad, ys[i] + math.sin(a) * rad))
        shade = int(r.integers(-14, 15))
        fill = tuple(int(max(0, min(255, c + shade))) for c in chips[int(kinds[i])])
        # Drawn at its place and its wrapped places, so the floor tiles.
        for ox in (-n, 0, n):
            for oy in (-n, 0, n):
                draw.polygon([(x + ox, y + oy) for x, y in pts], fill=fill)
    albedo = np.asarray(img).astype(np.float64) / 255.0
    save_rgb("terrazzo_albedo.png", albedo)
    fine = spectral(n, 403, 1.0, low=32)
    rough = np.clip(0.24 + 0.08 * (binder - 0.5) + 0.05 * (fine - 0.5), 0.0, 1.0)
    save_orm("terrazzo_orm.png", np.ones_like(rough), rough)


def paving() -> None:
    """The portico's and the terrace's floor: slabs of the same limestone in a running bond,
    3.6 metres in the image, six courses of slabs 1.2 m long."""
    n = 1024
    courses, per_course = 6, 3
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    rv = v * courses
    row = np.floor(rv)
    fv = rv - row
    ru = u * per_course + 0.5 * (row % 2)
    col = np.floor(ru)
    fu = ru - col
    joint_w = 0.012 * per_course
    joint_h = 0.012 * courses
    joint = np.minimum(np.minimum(fu, 1.0 - fu) / joint_w, np.minimum(fv, 1.0 - fv) / joint_h)
    joint = np.clip(joint, 0.0, 1.0)
    slab_id = ((col % per_course).astype(np.int64) * 31 + row.astype(np.int64) * 131) % 997
    tint = rng(501).random(997)[slab_id]
    tilt_x = rng(502).standard_normal(997)[slab_id] * 0.02
    tilt_y = rng(503).standard_normal(997)[slab_id] * 0.02
    broad = spectral(n, 504, 2.2, low=1, high=24)
    grain = spectral(n, 505, 1.1, low=24)
    wear = spectral(n, 506, 2.4, low=1, high=8)
    height = 0.75 * joint + 0.1 * grain + 0.08 * broad + tilt_x * fu + tilt_y * fv
    height = (height - height.min()) / (height.max() - height.min())
    shade = (0.84 + 0.12 * (tint - 0.5) + 0.1 * (broad - 0.5) + 0.06 * (grain - 0.5)
             + 0.05 * (wear - 0.5))
    shade = shade * (0.55 + 0.45 * joint)
    save_rgb("paving_albedo.png", colour((0.66, 0.61, 0.52), shade))
    save_rgb("paving_normal.png", normal_map(height, 4.0))
    rough = np.clip(0.7 + 0.1 * (grain - 0.5) - 0.12 * (wear - 0.5) + 0.2 * (1.0 - joint),
                    0.0, 1.0)
    save_orm("paving_orm.png", 0.55 + 0.45 * joint, rough)


def painterly(img: Image.Image, seed: int, amount: float) -> np.ndarray:
    """Soften a drawing into something laid on wet plaster: blurred, mottled, a little faded."""
    a = np.asarray(img.filter(ImageFilter.GaussianBlur(1.2))).astype(np.float64) / 255.0
    h, w = a.shape[:2]
    mottle = spectral(h, seed, 2.0, low=1, high=30, aspect=w / h)
    fine = spectral(h, seed + 1, 1.0, low=40, aspect=w / h)
    shade = 1.0 + amount * (mottle - 0.5) + 0.5 * amount * (fine - 0.5)
    faded = a * 0.88 + 0.1
    return np.clip(faded * shade[..., None], 0.0, 1.0)


def fresco_wall() -> None:
    """The hall's walls: a quarter of the round painted as one bay of feigned architecture --
    a marbled dado, two painted Ionic pilasters, a landscape between them as if seen through
    an opening, and a frieze of garlands under the balcony. Painted here, not traced: nothing
    of the hall's real frescoes is copied.

    The image is a quarter of the circumference (8.4 m) wide and the wall's height (8.4 m)
    tall, and the mesh repeats it four times round."""
    w, h = 1024, 1024
    img = Image.new("RGB", (w, h), (226, 214, 190))
    d = ImageDraw.Draw(img)
    px = h / 8.4  # pixels a metre

    def y(m: float) -> float:
        return h - m * px

    # The landscape, in the field between the pilasters (1.4 m to 7.0 m up).
    top, bottom = y(6.6), y(1.6)
    left, right = 0.2 * w, 0.8 * w
    for i in range(int(bottom - top)):
        t = i / (bottom - top)
        sky = (int(150 + 70 * t), int(178 + 50 * t), int(204 + 30 * t))
        d.line([(left, top + i), (right, top + i)], fill=sky)
    r = rng(601)
    # Clouds.
    for _ in range(18):
        cx = left + r.random() * (right - left)
        cy = top + r.random() * (bottom - top) * 0.45
        for k in range(6):
            rx = 20 + r.random() * 40
            ry = 8 + r.random() * 14
            ox = (r.random() - 0.5) * 70
            oy = (r.random() - 0.5) * 16
            d.ellipse([cx + ox - rx, cy + oy - ry, cx + ox + rx, cy + oy + ry],
                      fill=(240, 236, 228))
    # Hills, far to near: bluer and paler with distance.
    horizon = top + (bottom - top) * 0.58
    bands = [((140, 160, 170), 0.0, 22.0), ((120, 140, 120), 18.0, 34.0),
             ((96, 118, 78), 40.0, 30.0), ((84, 100, 58), 70.0, 26.0)]
    for (fill, rise, amp) in bands:
        phase = r.random() * math.tau
        freq = 1.5 + r.random() * 2.0
        pts = [(left, bottom)]
        for i in range(0, 101):
            xx = left + (right - left) * i / 100
            yy = horizon + rise - amp * (0.5 + 0.5 * math.sin(phase + freq * math.tau * i / 100))
            pts.append((xx, yy))
        pts.append((right, bottom))
        d.polygon(pts, fill=fill)
    # Cypresses and a villa on the far hill: the Veneto as a painter would put it.
    for i in range(7):
        tx = left + (0.08 + 0.13 * i + r.random() * 0.04) * (right - left)
        base = horizon + 60 + r.random() * 30
        tall = 70 + r.random() * 60
        d.polygon([(tx - 7, base), (tx, base - tall), (tx + 7, base)], fill=(46, 62, 38))
    vx = left + (right - left) * 0.62
    vy = horizon + 22
    d.rectangle([vx - 22, vy - 16, vx + 22, vy], fill=(222, 210, 186))
    d.polygon([(vx - 26, vy - 16), (vx, vy - 28), (vx + 26, vy - 16)], fill=(170, 92, 64))
    # The feigned opening's frame.
    d.rectangle([left - 14, top - 14, right + 14, top], fill=(196, 176, 140))
    d.rectangle([left - 14, bottom, right + 14, bottom + 18], fill=(196, 176, 140))
    # The pilasters, painted as stone with a shadow to the right of each.
    for cx in (0.1 * w, 0.9 * w):
        pw = 0.07 * w
        d.rectangle([cx - pw, y(7.0), cx + pw, y(1.2)], fill=(214, 200, 172))
        d.rectangle([cx + pw, y(7.0), cx + pw + 10, y(1.2)], fill=(150, 132, 104))
        for k in range(5):
            fx = cx - pw + (k + 0.5) * (2 * pw / 5)
            d.line([(fx, y(6.6)), (fx, y(1.6))], fill=(186, 170, 140), width=3)
        # Volutes, as two circles under an abacus.
        d.rectangle([cx - pw - 10, y(7.15), cx + pw + 10, y(7.0)], fill=(206, 190, 160))
        for s in (-1, 1):
            d.ellipse([cx + s * pw - 14, y(7.0) - 2, cx + s * pw + 14, y(7.0) + 26],
                      outline=(150, 128, 96), width=4)
    # The dado: marbled panels.
    d.rectangle([0, y(1.2), w, h], fill=(150, 108, 92))
    for i in range(4):
        x0 = i * w / 4 + 18
        d.rectangle([x0, y(1.05), x0 + w / 4 - 36, y(0.2)], fill=(176, 140, 120),
                    outline=(120, 84, 70), width=5)
    d.rectangle([0, y(1.25), w, y(1.15)], fill=(210, 194, 164))
    # The frieze: an ochre band with garlands hung between rosettes.
    d.rectangle([0, y(8.4), w, y(7.25)], fill=(196, 160, 104))
    for i in range(8):
        x0 = i * w / 8
        x1 = x0 + w / 8
        pts = [(x0 + (x1 - x0) * t / 20,
                y(8.1) + 38 * math.sin(math.pi * t / 20)) for t in range(21)]
        d.line(pts, fill=(76, 104, 52), width=12)
        d.ellipse([x0 - 9, y(8.1) - 9, x0 + 9, y(8.1) + 9], fill=(170, 60, 50))
    a = painterly(img, 602, 0.16)
    marble = spectral(h, 603, 1.6, low=4, high=80)
    veins = np.clip(1.0 - np.abs(marble - 0.5) * 18.0, 0.0, 1.0)
    dado = np.zeros((h, w))
    dado[int(y(1.2)):, :] = 1.0
    a = a * (1.0 - 0.25 * (veins * dado)[..., None])
    save_rgb("fresco_wall_albedo.png", a)


def fresco_dome() -> None:
    """The dome's inside: an eighth of it per repeat, sky at the oculus and painted coffers
    lower down, with a gilded rib at each edge. u runs round the dome, v from the oculus (top
    of the image) to the springing (bottom)."""
    w, h = 512, 1024
    img = Image.new("RGB", (w, h), (200, 190, 170))
    d = ImageDraw.Draw(img)
    # Sky, lightest at the oculus.
    for i in range(h):
        t = i / h
        if t < 0.55:
            k = t / 0.55
            c = (int(236 - 70 * k), int(232 - 50 * k), int(214 - 20 * k))
            d.line([(0, i), (w, i)], fill=c)
    r = rng(701)
    for _ in range(26):
        cx = r.random() * w
        cy = 0.1 * h + r.random() * 0.4 * h
        for k in range(5):
            rx = 26 + r.random() * 44
            ry = 12 + r.random() * 18
            ox = (r.random() - 0.5) * 80
            oy = (r.random() - 0.5) * 20
            for wrap in (-w, 0, w):
                d.ellipse([cx + ox + wrap - rx, cy + oy - ry, cx + ox + wrap + rx, cy + oy + ry],
                          fill=(244, 238, 226))
    # Painted coffers, three rows, below the sky.
    rows = [(0.58, 0.70), (0.72, 0.83), (0.85, 0.95)]
    for (a0, a1) in rows:
        for j in range(2):
            x0 = (j + 0.12) * w / 2
            x1 = (j + 0.88) * w / 2
            d.rectangle([x0, a0 * h, x1, a1 * h], fill=(168, 150, 120))
            d.rectangle([x0 + 12, a0 * h + 12, x1 - 12, a1 * h - 12], fill=(130, 110, 86))
            cx = (x0 + x1) / 2
            cy = (a0 + a1) / 2 * h
            d.ellipse([cx - 16, cy - 16, cx + 16, cy + 16], fill=(206, 170, 96))
    # The band where the dome springs.
    d.rectangle([0, 0.96 * h, w, h], fill=(190, 156, 100))
    # The gilded ribs, at the repeat's edges so neighbouring repeats share them.
    for x in (0, w):
        d.rectangle([x - 14, 0.0, x + 14, h], fill=(204, 168, 92))
        d.rectangle([x - 4, 0.0, x + 4, h], fill=(150, 116, 60))
    a = painterly(img, 702, 0.14)
    save_rgb("fresco_dome_albedo.png", a)


def wood() -> None:
    """Walnut, for the doors and shutters: grain running up the image, half a metre wide."""
    n = 512
    v, u = np.mgrid[0:n, 0:n].astype(np.float64) / n
    warp = spectral(n, 801, 2.4, low=1, high=6)
    rings = np.sin((u * 18.0 + warp * 2.5) * math.tau)
    figure = spectral(n, 802, 1.2, low=8)
    streak = blur_periodic(np.repeat(spectral(n, 803, 1.0, low=8)[::16, :], 16, axis=0), 2.0)
    height = 0.5 + 0.2 * rings + 0.2 * (streak - 0.5) + 0.1 * (figure - 0.5)
    shade = 0.82 + 0.16 * rings + 0.12 * (streak - 0.5) + 0.06 * (figure - 0.5)
    save_rgb("wood_albedo.png", colour((0.22, 0.12, 0.065), shade))
    save_rgb("wood_normal.png", normal_map(height, 1.2))
    rough = np.clip(0.55 + 0.1 * (figure - 0.5) - 0.06 * rings, 0.0, 1.0)
    save_orm("wood_orm.png", np.ones_like(rough), rough)


def grass() -> None:
    """A lawn, two metres in the image: blades too small to draw, so it is colour and a
    little height."""
    n = 512
    broad = spectral(n, 901, 2.2, low=1, high=10)
    clumps = spectral(n, 902, 1.6, low=6, high=60)
    blades = spectral(n, 903, 0.6, low=60)
    dry = np.clip((spectral(n, 904, 2.0, low=1, high=8) - 0.6) * 3.0, 0.0, 1.0)
    shade = 0.75 + 0.2 * (clumps - 0.5) + 0.25 * (blades - 0.5) + 0.12 * (broad - 0.5)
    green = colour((0.075, 0.13, 0.035), shade)
    straw = colour((0.24, 0.2, 0.09), shade)
    albedo = green * (1.0 - dry[..., None]) + straw * dry[..., None]
    save_rgb("grass_albedo.png", albedo)
    height = 0.6 * blades + 0.4 * clumps
    save_rgb("grass_normal.png", normal_map(height, 6.0))
    rough = np.clip(0.9 + 0.05 * (blades - 0.5), 0.0, 1.0)
    save_orm("grass_orm.png", cavity(height, 2.0) * 0.5 + 0.5, rough)


def gravel() -> None:
    """Pale gravel for the paths: pebbles a centimetre or two across, a metre in the image."""
    n = 512
    img = Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(img)
    r = rng(1001)
    count = 7000
    xs = r.random(count) * n
    ys = r.random(count) * n
    rad = 2.0 + r.random(count) * 6.0
    tone = r.integers(90, 255, size=count)
    for i in range(count):
        for ox in (-n, 0, n):
            for oy in (-n, 0, n):
                x, yv = xs[i] + ox, ys[i] + oy
                d.ellipse([x - rad[i], yv - rad[i] * 0.8, x + rad[i], yv + rad[i] * 0.8],
                          fill=int(tone[i]))
    pebbles = np.asarray(img.filter(ImageFilter.GaussianBlur(0.8))).astype(np.float64) / 255.0
    height = blur_periodic(pebbles, 1.0)
    shade = 0.55 + 0.45 * pebbles
    save_rgb("gravel_albedo.png", colour((0.62, 0.58, 0.5), shade))
    save_rgb("gravel_normal.png", normal_map(height, 6.0))
    rough = np.clip(0.88 - 0.05 * pebbles, 0.0, 1.0)
    save_orm("gravel_orm.png", cavity(height, 2.0) * 0.6 + 0.4, rough)


def foliage() -> None:
    """A cypress's dense needles, for trees seen across the lawn."""
    n = 256
    clumps = spectral(n, 1101, 1.4, low=4)
    fine = spectral(n, 1102, 0.8, low=30)
    shade = 0.55 + 0.45 * clumps * (0.7 + 0.3 * fine)
    save_rgb("foliage_albedo.png", colour((0.03, 0.065, 0.025), shade))


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    which = set(sys.argv[1:])
    for job in (stone, plaster, roof_tiles, terrazzo, paving, fresco_wall, fresco_dome, wood,
                grass, gravel, foliage):
        if not which or job.__name__ in which:
            job()


if __name__ == "__main__":
    main()
