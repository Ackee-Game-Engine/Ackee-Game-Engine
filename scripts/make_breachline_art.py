#!/usr/bin/env python3
"""Makes Breachline's environment art: its textures, its decals and the pieces its ship is built of.

    python scripts/make_breachline_art.py

Needs Pillow, and nothing else. Everything is drawn and modelled here, from seeded noise and a
few dozen boxes and cylinders, so the sample still ships nothing that was downloaded; and a
rerun writes the same files.

What comes out, under `samples/breachline_assets`:

    textures/<name>_color.png     sRGB base colour
    textures/<name>_normal.png    tangent-space normals, +Y up as glTF has them
    textures/<name>_orm.png       occlusion in R, roughness in G, metallic in B: one file that a
                                  material names twice, as its occlusion map and as its
                                  metallic-roughness map
    textures/kit_emissive.png     what on the kit sheet glows
    textures/sign_<n>.png         a sector's name on a plate, colour and emissive map in one
    decals/*.png                  floor markings and stains, with alpha
    models/*.gltf                 what the game moves: the door, the crate, the barrel

The look is borrowed from the ships of Dead Space and Alien: Isolation: painted panels with
seams and rivets, grime that runs downwards, bare metal where edges have worn, hazard stripes
wherever something moves, and stencilled lettering that says where you are.

The big surfaces - deck, hull, ceiling, container - tile, a tile being `TILE_METRES` across, and
the level's boxes are given UVs in metres to match (`box_model`). Everything smaller is mapped
onto one sheet, `kit`, which is laid out in strips that run its whole width: a face picks a strip,
runs along it in U as far as it likes, and is fitted to it in V. That is a trim sheet, and it is
why a dozen models share one material.

`make_breachline_level.py` imports this module: for `box_model`, which writes a slab the first
time a size is asked for, and for the kit's meshes, which it merges - everything in a sector that
stands still and shares a material - into one model, since a rib, a beam and a skirting drawn
one at a time cost far more than the triangles in them.
"""

import base64
import json
import math
import random
import struct
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont, ImageMath

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "samples" / "breachline_assets"
TEXTURES = ASSETS / "textures"
DECALS = ASSETS / "decals"
MODELS = ASSETS / "models"

# How much of the ship one tile of a tiling texture covers, and the size it is drawn at.
TILE_METRES = 2.0
SIZE = 1024


# ----- Images ------------------------------------------------------------------------------------
#
# Heights and masks are drawn as 8-bit images with Pillow's own drawing and blurring, which are
# fast, and turned into floats (mode "F", 0 to 1) for the arithmetic, which `ImageMath` does a
# whole image at a time.

def calc(expression, **images):
    return ImageMath.unsafe_eval(expression, **images)


def to_float(image):
    return calc("float(a) / 255.0", a=image)


def to_byte(image):
    return calc("convert(min(max(a, 0.0), 1.0) * 255.0 + 0.5, 'L')", a=image)


def tiled(image, operation):
    """Runs a filter on an image as if it went on for ever: tiled 3x3, filtered, cropped back."""
    w, h = image.size
    sheet = Image.new(image.mode, (w * 3, h * 3))
    for x in range(3):
        for y in range(3):
            sheet.paste(image, (x * w, y * h))
    return operation(sheet).crop((w, h, w * 2, h * 2))


def blur(image, radius):
    return tiled(image, lambda sheet: sheet.filter(ImageFilter.GaussianBlur(radius)))


def noise(seed, cells, size=SIZE, stretch=(1, 1)):
    """Value noise that tiles: `cells` random values across, smoothed up to `size`.

    `stretch` draws fewer cells along an axis, which pulls the noise out into streaks along it."""
    cx, cy = max(1, cells // stretch[0]), max(1, cells // stretch[1])
    grid = Image.frombytes("L", (cx, cy), random.Random(seed).randbytes(cx * cy))
    # Two cells of the far side are wrapped round each edge before it is smoothed up, which is
    # as far as a bicubic reaches, and cropped off again after: the result meets itself.
    pad = 2
    sheet = Image.new("L", (cx + pad * 2, cy + pad * 2))
    for x in range(-1, 2):
        for y in range(-1, 2):
            sheet.paste(grid, (pad + x * cx, pad + y * cy))
    px, py = size // cx, size // cy
    sheet = sheet.resize(((cx + pad * 2) * px, (cy + pad * 2) * py), Image.BICUBIC)
    return sheet.crop((pad * px, pad * py, pad * px + cx * px, pad * py + cy * py)).resize((size, size))


def clouds(seed, cells=4, octaves=5, size=SIZE, stretch=(1, 1)):
    """Several noises on top of one another, each twice as fine and half as strong. Float, 0 to 1."""
    total, weight, amplitude = None, 0.0, 1.0
    for octave in range(octaves):
        layer = to_float(noise(seed * 31 + octave, cells * 2 ** octave, size, stretch))
        total = calc("a * k", a=layer, k=amplitude) if total is None else calc("t + a * k", t=total, a=layer, k=amplitude)
        weight += amplitude
        amplitude *= 0.5
    return calc("t / w", t=total, w=weight)


def levels(image, low, high):
    """Stretches `low`..`high` to 0..1 and clips: how a soft noise becomes patches with edges."""
    return calc("min(max((a - lo) / (hi - lo), 0.0), 1.0)", a=image, lo=low, hi=high)


def normal_map(height, strength):
    """Tangent-space normals from a height field, wrapping at the edges as the texture will."""
    left, right = ImageChops.offset(height, 1, 0), ImageChops.offset(height, -1, 0)
    above, below = ImageChops.offset(height, 0, 1), ImageChops.offset(height, 0, -1)
    dx = calc("(r - l) * s", r=right, l=left, s=strength)
    dy = calc("(b - a) * s", b=below, a=above, s=strength)
    scale = calc("(dx * dx + dy * dy + 1.0) ** -0.5", dx=dx, dy=dy)
    red = to_byte(calc("0.5 - dx * k * 0.5", dx=dx, k=scale))
    green = to_byte(calc("0.5 + dy * k * 0.5", dy=dy, k=scale))
    blue = to_byte(calc("0.5 + k * 0.5", k=scale))
    return Image.merge("RGB", (red, green, blue))


_SRGB = []


def colour(layers, size=SIZE):
    """Paints one flat colour over another through a mask, in order. Linear in, sRGB out.

    `layers` is a list of `(rgb, mask)`; the first mask is ignored, since it is the ground."""
    def srgb(value):
        return 12.92 * value if value <= 0.0031308 else 1.055 * value ** (1 / 2.4) - 0.055

    channels = None
    for rgb, mask in layers:
        if channels is None:
            channels = [Image.new("F", (size, size), c) for c in rgb]
        else:
            channels = [calc("c + (k - c) * m", c=c, k=k, m=mask) for c, k in zip(channels, rgb)]
    # Through a table sixteen bits wide, which is what Pillow looks an integer image up in: the
    # dark end of sRGB is steep, and eight bits of linear light would band there.
    if not _SRGB:
        _SRGB.extend(round(255 * srgb(i / 65535)) for i in range(65536))
    out = []
    for channel in channels:
        index = calc("convert(min(max(a, 0.0), 1.0) * 65535.0 + 0.5, 'I')", a=channel)
        out.append(index.point(_SRGB, "L"))
    return Image.merge("RGB", out)


def shade(image, by):
    """Multiplies an sRGB image by a float mask, roughly: dirt and wear over finished paint."""
    factor = to_byte(by)
    return ImageChops.multiply(image, Image.merge("RGB", (factor, factor, factor)))


def orm(occlusion, roughness, metallic):
    return Image.merge("RGB", (to_byte(occlusion), to_byte(roughness), to_byte(metallic)))


def save(image, folder, name):
    folder.mkdir(parents=True, exist_ok=True)
    image.save(folder / name, optimize=True)


class Canvas:
    """An 8-bit drawing, in metres or in pixels, drawn at twice the size and shrunk for its edges."""

    def __init__(self, size=SIZE, fill=0, metres=TILE_METRES):
        self.size = size
        self.scale = 2
        self.per_metre = size * self.scale / metres
        self.image = Image.new("L", (size * self.scale, size * self.scale), fill)
        self.draw = ImageDraw.Draw(self.image)

    def px(self, *values):
        return [v * self.per_metre for v in values]

    def rect(self, x0, y0, x1, y1, fill, radius=0.0):
        box = self.px(x0, y0, x1, y1)
        if radius > 0.0:
            self.draw.rounded_rectangle(box, radius * self.per_metre, fill=fill)
        else:
            self.draw.rectangle(box, fill=fill)

    def disc(self, x, y, radius, fill):
        self.draw.ellipse(self.px(x - radius, y - radius, x + radius, y + radius), fill=fill)

    def line(self, x0, y0, x1, y1, width, fill):
        self.draw.line(self.px(x0, y0, x1, y1), fill=fill, width=max(1, round(width * self.per_metre)))

    def polygon(self, points, fill):
        self.draw.polygon([tuple(self.px(*p)) for p in points], fill=fill)

    def done(self, soften=0.0):
        image = self.image.resize((self.size, self.size), Image.LANCZOS)
        return blur(image, soften) if soften > 0.0 else image


# ----- The tiling surfaces -----------------------------------------------------------------------

def wear_and_grime(seed, seams, streak_cells=48):
    """The two things that make a painted panel look used. `seams` is a mask of where panels meet.

    Wear is paint gone from the edges, in patches; grime gathers in the seams and runs down."""
    edges = to_float(blur(seams, 5.0))
    patches = levels(clouds(seed, 6, 5), 0.42, 0.62)
    wear = levels(calc("e * 2.2 * p", e=edges, p=patches), 0.25, 0.5)
    streaks = clouds(seed + 1, streak_cells, 3, stretch=(1, 12))
    grime = calc("min(e * 1.2 + s * s * s * 0.8, 1.0) * (0.3 + 0.7 * c)", e=edges, s=streaks, c=clouds(seed + 2, 3, 4))
    return wear, grime


def make_deck():
    """Deck plates a metre square: sealed seams, a screw at each corner, the scuffs of boots.

    Coated and fairly glossy, because the deck is where the ship's reflections are; the seams and
    the scuffs are what break the mirror up."""
    seams, screws, tread = Canvas(), Canvas(), Canvas()
    for i in range(3):
        at = i * 1.0
        seams.line(at, 0, at, 2, 0.022, 255)
        seams.line(0, at, 2, at, 0.022, 255)
    for x in (0.0, 1.0):
        for y in (0.0, 1.0):
            for dx, dy in ((0.09, 0.09), (0.91, 0.09), (0.09, 0.91), (0.91, 0.91)):
                screws.disc(x + dx, y + dy, 0.02, 255)
            # A strip of raised tread across the middle of each plate.
            for k in range(9):
                tx = x + 0.2 + k * 0.075
                tread.rect(tx, y + 0.3, tx + 0.03, y + 0.7, 255, radius=0.012)
    seams, screws, tread = seams.done(), screws.done(0.6), tread.done(0.8)

    scratches = levels(clouds(11, 64, 3, stretch=(16, 1)), 0.55, 0.8)
    scuffs = levels(clouds(12, 5, 5), 0.5, 0.75)
    wear, grime = wear_and_grime(13, seams, streak_cells=6)
    height = calc(
        "0.5 - s * 0.5 + w * 0.12 + t * 0.2 - c * 0.008 + n * 0.004",
        s=to_float(blur(seams, 1.2)), w=to_float(screws), t=to_float(tread), c=scratches, n=clouds(14, 96, 2),
    )
    seam_mask, tread_mask = to_float(seams), to_float(tread)
    base = colour([
        ((0.17, 0.18, 0.2), None),
        ((0.11, 0.115, 0.125), scuffs),
        ((0.3, 0.31, 0.33), calc("max(w, t * 0.6)", w=wear, t=tread_mask)),
        ((0.02, 0.02, 0.022), seam_mask),
    ])
    base = shade(base, calc("1.0 - g * 0.45", g=grime))
    # Kept within a narrow range but for the seams. The deck is traced for reflections up to a
    # roughness and not past it, and a roughness that swung across that line would cut every
    # reflection into the shape of the scuffs.
    rough = calc("min(0.34 + c * 0.06 + f * 0.1 + g * 0.12 + s * 0.6, 1.0)", c=scratches, f=scuffs, g=grime, s=seam_mask)
    occlusion = calc("1.0 - s * 0.6", s=to_float(blur(seams, 3.0)))
    metal = calc("min(0.35 + w * 0.6 + t * 0.4, 1.0)", w=wear, t=tread_mask)
    save(base, TEXTURES, "deck_color.png")
    save(normal_map(height, 6.0), TEXTURES, "deck_normal.png")
    save(orm(occlusion, rough, metal), TEXTURES, "deck_orm.png")


def make_hull():
    """Wall panels, in two courses a metre tall: big riveted plates with a rounded recess in
    each, and over them narrower ones, every other one louvred. Nothing in it belongs at one
    height - a wall may be ten metres of this - so what does, the skirting and the guide rail,
    is the level's to model."""
    seams, recess, rivets, slots = Canvas(), Canvas(), Canvas(), Canvas()
    for y in (0.0, 1.0, 2.0):
        seams.line(0, y, 2, y, 0.02, 255)
    for x in (0.0, 1.0, 2.0):
        seams.line(x, 1.0, x, 2.0, 0.02, 255)
    for x in (0.0, 0.5, 1.0, 1.5, 2.0):
        seams.line(x, 0.0, x, 1.0, 0.016, 255)
    for x in (0.0, 1.0):
        recess.rect(x + 0.12, 1.12, x + 0.88, 1.88, 255, radius=0.07)
        for k in range(6):
            for y in (1.06, 1.94):
                rivets.disc(x + 0.1 + k * 0.16, y, 0.013, 255)
        for k in range(5):
            for dx in (0.05, 0.95):
                rivets.disc(x + dx, 1.18 + k * 0.16, 0.013, 255)
    for k, x in enumerate((0.0, 0.5, 1.0, 1.5)):
        for y in (0.06, 0.94):
            for dx in (0.06, 0.44):
                rivets.disc(x + dx, y, 0.011, 255)
        if k % 2 == 1:
            for row in range(8):
                sy = 0.2 + row * 0.08
                slots.rect(x + 0.1, sy, x + 0.4, sy + 0.035, 255, radius=0.015)
    seams, recess, rivets, slots = seams.done(), recess.done(2.5), rivets.done(0.7), slots.done(0.8)

    wear, grime = wear_and_grime(21, seams)
    dents = clouds(22, 3, 3)
    height = calc(
        "0.5 - s * 0.45 - r * 0.1 + v * 0.14 - k * 0.3 + d * 0.06 + n * 0.012",
        s=to_float(blur(seams, 1.0)), r=to_float(recess), v=to_float(rivets), k=to_float(slots), d=dents, n=clouds(23, 128, 2),
    )
    base = colour([
        ((0.46, 0.48, 0.51), None),
        ((0.4, 0.42, 0.45), to_float(recess)),
        ((0.6, 0.59, 0.56), wear),
        ((0.03, 0.03, 0.035), calc("max(a, b)", a=to_float(seams), b=to_float(slots))),
    ])
    base = shade(base, calc("1.0 - g * 0.5", g=grime))
    rough = calc("min(0.62 + g * 0.3 - w * 0.25 + n * 0.1, 1.0)", g=grime, w=wear, n=clouds(24, 16, 3))
    occlusion = calc("1.0 - s * 0.55 - r * 0.12 - k * 0.5", s=to_float(blur(seams, 3.0)), r=to_float(recess), k=to_float(blur(slots, 2.0)))
    metal = calc("min(0.15 + w * 0.8, 1.0)", w=wear)
    save(base, TEXTURES, "hull_color.png")
    save(normal_map(height, 5.0), TEXTURES, "hull_normal.png")
    save(orm(occlusion, rough, metal), TEXTURES, "hull_orm.png")


def make_ceiling():
    """Dark ceiling panels, every other one a grille of slots."""
    seams, slots = Canvas(), Canvas()
    for i in range(3):
        seams.line(i * 1.0, 0, i * 1.0, 2, 0.03, 255)
        seams.line(0, i * 1.0, 2, i * 1.0, 0.03, 255)
    for x, y in ((0.0, 0.0), (1.0, 1.0)):
        for k in range(10):
            sy = y + 0.14 + k * 0.075
            slots.rect(x + 0.14, sy, x + 0.86, sy + 0.035, 255, radius=0.015)
    seams, slots = seams.done(), slots.done(0.8)
    wear, grime = wear_and_grime(31, seams, streak_cells=5)
    height = calc("0.5 - s * 0.4 - g * 0.35 + n * 0.015", s=to_float(blur(seams, 1.5)), g=to_float(slots), n=clouds(32, 96, 2))
    base = colour([
        ((0.2, 0.21, 0.23), None),
        ((0.36, 0.37, 0.4), wear),
        ((0.015, 0.015, 0.018), calc("max(a, b)", a=to_float(seams), b=to_float(slots))),
    ])
    base = shade(base, calc("1.0 - g * 0.4", g=grime))
    rough = calc("min(0.72 + g * 0.2 - w * 0.2, 1.0)", g=grime, w=wear)
    occlusion = calc("1.0 - s * 0.5 - g * 0.6", s=to_float(blur(seams, 3.0)), g=to_float(blur(slots, 2.0)))
    save(base, TEXTURES, "ceiling_color.png")
    save(normal_map(height, 5.0), TEXTURES, "ceiling_normal.png")
    save(orm(occlusion, rough, calc("0.2 + w * 0.7", w=wear)), TEXTURES, "ceiling_orm.png")


def make_container_texture():
    """The side of a shipping container: corrugated steel, white paint for the level to tint,
    chipped at the ribs and rusting from the bottom up."""
    ribs = Canvas()
    for k in range(10):
        x = k * 0.2
        ribs.polygon([(x + 0.02, 0), (x + 0.07, 0), (x + 0.07, 2), (x + 0.02, 2)], 255)
    ribs = blur(ribs.done(), 3.0)
    corrugation = to_float(ribs)
    edges = to_float(blur(ribs.filter(ImageFilter.FIND_EDGES), 1.5))
    chips = levels(calc("e * 3.0 * p", e=edges, p=levels(clouds(41, 10, 5), 0.45, 0.65)), 0.3, 0.55)
    # Rust: patchy, and thicker towards the deck.
    rise = Image.linear_gradient("L").resize((SIZE, SIZE))
    rust = levels(calc("p * (0.2 + 1.3 * (float(r) / 255.0) ** 4)", p=clouds(42, 6, 6), r=rise), 0.4, 0.75)
    streaks = clouds(43, 40, 3, stretch=(1, 14))
    height = calc("0.5 + c * 0.45 - k * 0.03 + n * 0.012", c=corrugation, k=chips, n=clouds(44, 128, 2))
    base = colour([
        ((0.8, 0.8, 0.8), None),
        ((0.28, 0.27, 0.27), chips),
        ((0.3, 0.13, 0.06), calc("r * 0.85", r=rust)),
    ])
    base = shade(base, calc("1.0 - s * s * 0.25", s=streaks))
    rough = calc("min(0.55 + r * 0.4 + s * 0.15 - k * 0.15, 1.0)", r=rust, s=streaks, k=chips)
    occlusion = calc("0.75 + c * 0.25", c=corrugation)
    metal = calc("min(0.3 + k * 0.6, 1.0) * (1.0 - r * 0.8)", k=chips, r=rust)
    save(base, TEXTURES, "container_color.png")
    save(normal_map(height, 3.0), TEXTURES, "container_normal.png")
    save(orm(occlusion, rough, metal), TEXTURES, "container_orm.png")


# ----- The kit sheet -----------------------------------------------------------------------------
#
# Strips across the whole sheet, top to bottom. A strip is named, and has a height in pixels; a
# model's face asks for one by name. U runs along a strip for as long as it likes (the sheet
# tiles sideways), at `KIT_METRES` a width; V is fitted into the strip, with a margin, since a
# filtered sample at a strip's edge would otherwise pick up its neighbour.

KIT_METRES = 2.0
KIT_STRIPS = [
    ("panel", 224),     # painted plate: the default for anything
    ("dark", 160),      # dark bare metal: frames, legs, housings
    ("hazard", 112),    # yellow and black, diagonal
    ("vent", 128),      # louvres
    ("edge", 64),       # worn bright metal: bevels and lips
    ("rubber", 64),     # gaskets and grips
    ("light", 48),      # a strip that glows
    ("screen", 160),    # a console's display
    ("white", 64),      # clean paint for the level to tint
]


def kit_rows():
    rows, y = {}, 0
    for name, tall in KIT_STRIPS:
        rows[name] = (y, y + tall)
        y += tall
    assert y == SIZE, y
    return rows


def strip_v(name, margin=3):
    top, bottom = kit_rows()[name]
    return (top + margin) / SIZE, (bottom - margin) / SIZE


def make_kit():
    rows = kit_rows()
    px = SIZE / KIT_METRES

    def band(name):
        mask = Image.new("L", (SIZE, SIZE), 0)
        ImageDraw.Draw(mask).rectangle((0, rows[name][0], SIZE, rows[name][1] - 1), fill=255)
        return mask

    masks = {name: to_float(band(name)) for name, _ in KIT_STRIPS}
    grain = clouds(51, 8, 5)
    fine = clouds(52, 128, 2)
    brushed = clouds(53, 96, 3, stretch=(24, 1))

    # Height: what is raised and what is cut in, strip by strip.
    raised, cut = Image.new("L", (SIZE, SIZE), 0), Image.new("L", (SIZE, SIZE), 0)
    up, down = ImageDraw.Draw(raised), ImageDraw.Draw(cut)
    top, bottom = rows["panel"]
    for k in range(4):
        x = k * SIZE // 4
        down.line((x, top, x, bottom), fill=255, width=4)
        for y in (top + 16, bottom - 16):
            for dx in (20, SIZE // 4 - 20):
                up.ellipse((x + dx - 6, y - 6, x + dx + 6, y + 6), fill=255)
    top, bottom = rows["vent"]
    for k in range(5):
        y = top + 14 + k * 22
        down.rounded_rectangle((24, y, SIZE - 24, y + 11), 5, fill=255)
    top, bottom = rows["dark"]
    for k in range(16):
        x = 32 + k * 64
        up.ellipse((x - 7, top + 20, x + 7, top + 34), fill=255)
        up.ellipse((x - 7, bottom - 34, x + 7, bottom - 20), fill=255)
    top, bottom = rows["rubber"]
    for k in range(64):
        down.line((k * 16, top + 6, k * 16 + 8, bottom - 6), fill=255, width=3)
    raised, cut = blur(raised, 1.5), blur(cut, 1.2)

    # The hazard stripes: a diagonal every 25 centimetres, wrapping across the sheet's width.
    top, bottom = rows["hazard"]
    stripes = Image.new("L", (SIZE * 2, SIZE * 2), 0)
    draw = ImageDraw.Draw(stripes)
    period, tall = int(0.25 * px) * 2, (bottom - top) * 2
    for k in range(-2, SIZE * 2 // period + 3):
        x = k * period
        draw.polygon([(x, top * 2 + tall), (x + period // 2, top * 2 + tall), (x + period // 2 + tall, top * 2), (x + tall, top * 2)], fill=255)
    stripes = to_float(stripes.resize((SIZE, SIZE), Image.LANCZOS))
    stripes = calc("s * m", s=stripes, m=masks["hazard"])

    # The screen: rows of readout, a graph, a frame. Drawn once, read as emissive and as colour.
    top, bottom = rows["screen"]
    screen = Image.new("L", (SIZE, SIZE), 0)
    draw = ImageDraw.Draw(screen)
    font = ImageFont.load_default(size=17)
    words = random.Random(54)
    for column in range(4):
        x = 20 + column * 256
        draw.rectangle((x - 8, top + 10, x + 232, bottom - 10), outline=150, width=2)
        draw.text((x, top + 16), ["HALCYON DRIFT", "DOOR CONTROL", "SECTOR STATUS", "REACTOR LINK"][column], fill=255, font=font)
        for line in range(4):
            y = top + 46 + line * 22
            draw.rectangle((x, y + 4, x + 8, y + 12), fill=255 if words.random() < 0.5 else 90)
            draw.line((x + 16, y + 8, x + 16 + words.randrange(60, 200), y + 8), fill=170, width=5)
        points = [(x + 4 + k * 12, bottom - 22 - words.randrange(0, 18)) for k in range(19)]
        draw.line(points, fill=255, width=2)
    screen = to_float(screen)
    scanlines = Image.new("L", (SIZE, SIZE), 255)
    lines = ImageDraw.Draw(scanlines)
    for y in range(top, bottom, 3):
        lines.line((0, y, SIZE, y), fill=170)
    screen = calc("s * float(l) / 255.0", s=screen, l=scanlines)

    glow = calc("max(m, s)", m=masks["light"], s=screen)

    # Wear: bright metal through paint, wherever the height changes and along every strip's edges.
    relief = ImageChops.lighter(raised, cut)
    wear = levels(calc("float(e) / 255.0 * 2.5 * p", e=blur(relief, 4.0), p=levels(grain, 0.4, 0.6)), 0.3, 0.55)
    wear = calc("w * (1.0 - r) * (1.0 - l) * (1.0 - s)", w=wear, r=masks["rubber"], l=masks["light"], s=masks["screen"])
    painted = calc("p + h + v + w", p=masks["panel"], h=masks["hazard"], v=masks["vent"], w=masks["white"])

    base = colour([
        ((0.42, 0.44, 0.47), None),
        ((0.075, 0.078, 0.085), masks["dark"]),
        ((0.85, 0.55, 0.03), masks["hazard"]),
        ((0.02, 0.02, 0.02), stripes),
        ((0.3, 0.31, 0.33), masks["vent"]),
        ((0.62, 0.63, 0.65), masks["edge"]),
        ((0.025, 0.025, 0.028), masks["rubber"]),
        ((0.9, 0.9, 0.9), masks["light"]),
        ((0.01, 0.02, 0.025), masks["screen"]),
        ((0.35, 0.8, 1.0), screen),
        ((0.85, 0.85, 0.85), masks["white"]),
        ((0.6, 0.6, 0.58), wear),
        ((0.01, 0.01, 0.012), calc("float(c) / 255.0 * (1.0 - s)", c=cut, s=masks["screen"])),
    ])
    dirt = calc("1.0 - (g * 0.35 + f * 0.1) * (1.0 - l) * (1.0 - s)", g=grain, f=fine, l=masks["light"], s=masks["screen"])
    base = shade(base, dirt)
    height = calc(
        "0.5 + float(u) / 255.0 * 0.22 - float(c) / 255.0 * 0.4 + f * 0.012 + b * 0.03 * (d + e)",
        u=raised, c=cut, f=fine, b=brushed, d=masks["dark"], e=masks["edge"],
    )
    rough = calc(
        "min(max(0.58 * p + 0.38 * d + 0.3 * e + 0.9 * r + 0.35 * l + 0.12 * s + g * 0.18 + b * 0.12 * (d + e) - w * 0.2, 0.05), 1.0)",
        p=painted, d=masks["dark"], e=masks["edge"], r=masks["rubber"], l=masks["light"], s=masks["screen"], g=grain, b=brushed, w=wear,
    )
    metal = calc("min(0.12 * p + 0.85 * d + 0.95 * e + w * 0.8, 1.0)", p=painted, d=masks["dark"], e=masks["edge"], w=wear)
    occlusion = calc("1.0 - float(c) / 255.0 * 0.6", c=blur(cut, 2.5))
    save(base, TEXTURES, "kit_color.png")
    save(normal_map(height, 5.0), TEXTURES, "kit_normal.png")
    save(orm(occlusion, rough, metal), TEXTURES, "kit_orm.png")
    glow = to_byte(glow)
    save(Image.merge("RGB", (glow, glow, glow)), TEXTURES, "kit_emissive.png")


# ----- Decals ------------------------------------------------------------------------------------

def worn(alpha, seed, size):
    """Paint that has been walked on and scrubbed at: an alpha with patches gone from it."""
    gone = levels(clouds(seed, 10, 5, size=size[0]), 0.35, 0.6).resize(size)
    return to_byte(calc("float(a) / 255.0 * (0.25 + 0.75 * g)", a=alpha, g=gone))


SIGNS = ["DOCKING RING", "CARGO BAY", "THE SPINE", "CREW DECK", "REACTOR", "POD BAY"]


def make_signs():
    """A sector's name on a backlit plate: a number in a box, the name beside it, a rule beneath.

    One image does for the colour and for the emissive map, since what glows is the lettering;
    the level lights each in its sector's colour. Plates and not decals, because the engine
    draws decals from 256-pixel squares and lettering wants better."""
    big, small, tiny = (ImageFont.load_default(size=n) for n in (150, 74, 34))
    for index, name in enumerate(SIGNS):
        size = (1024, 256)
        plate = Image.new("L", size, 10)
        draw = ImageDraw.Draw(plate)
        draw.rectangle((3, 3, size[0] - 4, size[1] - 4), outline=70, width=5)
        draw.rectangle((22, 22, 234, 234), outline=255, width=10)
        draw.text((128, 124), f"{index + 1:02}", fill=255, font=big, anchor="mm")
        draw.text((270, 92), name, fill=255, font=small, anchor="lm")
        draw.rectangle((270, 150, 1000, 160), fill=255)
        draw.text((270, 200), "HALCYON DRIFT  //  DECK C", fill=170, font=tiny, anchor="lm")
        gone = levels(clouds(60 + index, 12, 4, size=256), 0.3, 0.5).resize(size)
        plate = to_byte(calc("float(p) / 255.0 * (0.55 + 0.45 * g)", p=plate, g=gone))
        save(Image.merge("RGB", (plate, plate, plate)), TEXTURES, f"sign_{index + 1}.png")


def make_decals():
    size = (1024, 256)
    # Chevrons across a threshold, yellow on bare deck.
    alpha = Image.new("L", (size[0] * 2, size[1] * 2), 0)
    draw = ImageDraw.Draw(alpha)
    for k in range(-2, 12):
        x, tall = k * 220, size[1] * 2
        draw.polygon([(x, tall), (x + 110, tall), (x + 110 + tall // 2, tall // 2), (x + 110, 0), (x, 0), (x + tall // 2, tall // 2)], fill=255)
    alpha = alpha.resize(size, Image.LANCZOS)
    red, green, blue = Image.new("L", size, 230), Image.new("L", size, 160), Image.new("L", size, 10)
    save(Image.merge("RGBA", (red, green, blue, worn(alpha, 70, size))), DECALS, "chevrons.png")

    # A stain: something leaked here once. Dark, soft-edged, and mostly a change of roughness.
    size = (512, 512)
    falloff = Image.new("L", size, 0)
    ImageDraw.Draw(falloff).ellipse((60, 60, 452, 452), fill=255)
    falloff = falloff.filter(ImageFilter.GaussianBlur(50))
    blotch = levels(clouds(71, 4, 5, size=512), 0.4, 0.62)
    alpha = to_byte(calc("float(f) / 255.0 * b", f=falloff, b=blotch))
    dark = Image.new("L", size, 12)
    save(Image.merge("RGBA", (dark, dark, dark, alpha)), DECALS, "stain.png")


# ----- Meshes ------------------------------------------------------------------------------------

def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def unit(v):
    length = math.sqrt(sum(c * c for c in v)) or 1.0
    return tuple(c / length for c in v)


class Mesh:
    """Triangles with a normal and a UV at every corner. Faces are flat unless told otherwise."""

    def __init__(self):
        self.positions, self.normals, self.uvs, self.indices = [], [], [], []
        # Where a tiling texture's tile starts: a wall's is the deck, so that the kick plate
        # along the bottom of the hull texture is along the bottom of the wall.
        self.origin = (0.0, 0.0, 0.0)
        self.tile = TILE_METRES

    def quad(self, corners, uvs, normals=None):
        """Four corners, anticlockwise seen from outside."""
        flat = unit(cross(sub(corners[1], corners[0]), sub(corners[3], corners[0])))
        start = len(self.positions)
        for k in range(4):
            self.positions.append(corners[k])
            self.normals.append(normals[k] if normals else flat)
            self.uvs.append(uvs[k])
        self.indices += [start, start + 1, start + 2, start, start + 2, start + 3]

    def triangle(self, corners, uvs):
        flat = unit(cross(sub(corners[1], corners[0]), sub(corners[2], corners[0])))
        start = len(self.positions)
        for k in range(3):
            self.positions.append(corners[k])
            self.normals.append(flat)
            self.uvs.append(uvs[k])
        self.indices += [start, start + 1, start + 2]

    # -- What a face is textured with --

    def world_uv(self, corner, axis_u, axis_v, origin=(0.0, 0.0, 0.0)):
        """UVs in tiles of `TILE_METRES`, along two of the mesh's own axes. V runs down the image,
        so a wall's is taken downwards, and the bottom of a tile is the deck."""
        u = sum((corner[k] - origin[k]) * axis_u[k] for k in range(3)) / self.tile
        v = -sum((corner[k] - origin[k]) * axis_v[k] for k in range(3)) / self.tile
        return (u, v)

    def face(self, corners, strip=None, u_offset=0.0):
        """A quad, textured from the kit sheet's `strip` or, with none, in metres.

        From a strip: U is the distance along the face's first edge, V fits the strip to the
        face's other edge. Faces taller than they are long are turned, so that a strip always runs
        the long way and is never stretched down a post."""
        across, up = sub(corners[1], corners[0]), sub(corners[3], corners[0])
        long, tall = math.sqrt(sum(c * c for c in across)), math.sqrt(sum(c * c for c in up))
        if strip is None:
            normal = unit(cross(across, up))
            if abs(normal[1]) > 0.7:
                axes = ((1, 0, 0), (0, 0, -1))
            elif abs(normal[0]) > 0.7:
                axes = ((0, 0, -normal[0]), (0, 1, 0))
            else:
                axes = ((normal[2], 0, 0), (0, 1, 0))
            self.quad(corners, [self.world_uv(c, *axes, self.origin) for c in corners])
            return
        v0, v1 = strip_v(strip)
        if tall > long * 1.5:
            u1 = tall / KIT_METRES
            uvs = [(u_offset, v0), (u_offset, v1), (u_offset + u1, v1), (u_offset + u1, v0)]
            self.quad(corners, [uvs[1], uvs[0], uvs[3], uvs[2]])
        else:
            u1 = long / KIT_METRES
            self.quad(corners, [(u_offset, v1), (u_offset + u1, v1), (u_offset + u1, v0), (u_offset, v0)])

    def box(self, centre, size, strip=None, bevel=0.0, edge="edge", skip=()):
        """A box, its edges chamfered by `bevel` and the chamfers taken from the `edge` strip:
        a sharp cube is what nothing real is, and a chamfer is where the light catches.

        `skip` names faces to leave out ("+x", "-y", ...), for where one box stands on another."""
        cx, cy, cz = centre
        hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
        b = min(bevel, hx * 0.49, hy * 0.49, hz * 0.49)

        def p(x, y, z):
            return (cx + x, cy + y, cz + z)

        faces = {
            "+x": [p(hx, -hy + b, hz - b), p(hx, -hy + b, -hz + b), p(hx, hy - b, -hz + b), p(hx, hy - b, hz - b)],
            "-x": [p(-hx, -hy + b, -hz + b), p(-hx, -hy + b, hz - b), p(-hx, hy - b, hz - b), p(-hx, hy - b, -hz + b)],
            "+y": [p(-hx + b, hy, hz - b), p(hx - b, hy, hz - b), p(hx - b, hy, -hz + b), p(-hx + b, hy, -hz + b)],
            "-y": [p(-hx + b, -hy, -hz + b), p(hx - b, -hy, -hz + b), p(hx - b, -hy, hz - b), p(-hx + b, -hy, hz - b)],
            "+z": [p(-hx + b, -hy + b, hz), p(hx - b, -hy + b, hz), p(hx - b, hy - b, hz), p(-hx + b, hy - b, hz)],
            "-z": [p(hx - b, -hy + b, -hz), p(-hx + b, -hy + b, -hz), p(-hx + b, hy - b, -hz), p(hx - b, hy - b, -hz)],
        }
        for name, corners in faces.items():
            if name not in skip:
                self.face(corners, strip)
        if b <= 0.0:
            return
        # Twelve chamfers, each between two faces, and eight corners between three.
        signs = (-1, 1)
        for sy in signs:
            for sz in signs:
                a, c = p(-hx + b, sy * hy, sz * (hz - b)), p(hx - b, sy * hy, sz * (hz - b))
                d, e = p(hx - b, sy * (hy - b), sz * hz), p(-hx + b, sy * (hy - b), sz * hz)
                self.face([a, c, d, e] if sy * sz > 0 else [c, a, e, d], edge)
        for sx in signs:
            for sz in signs:
                a, c = p(sx * hx, -hy + b, sz * (hz - b)), p(sx * hx, hy - b, sz * (hz - b))
                d, e = p(sx * (hx - b), hy - b, sz * hz), p(sx * (hx - b), -hy + b, sz * hz)
                self.face([a, c, d, e] if sx * sz < 0 else [c, a, e, d], edge)
        for sx in signs:
            for sy in signs:
                a, c = p(sx * hx, sy * (hy - b), -hz + b), p(sx * hx, sy * (hy - b), hz - b)
                d, e = p(sx * (hx - b), sy * hy, hz - b), p(sx * (hx - b), sy * hy, -hz + b)
                self.face([a, c, d, e] if sx * sy < 0 else [c, a, e, d], edge)
        v0, v1 = strip_v(edge)
        uvs = [(0.0, v1), (0.05, v1), (0.025, v0)]
        for sx in signs:
            for sy in signs:
                for sz in signs:
                    corners = [p(sx * hx, sy * (hy - b), sz * (hz - b)), p(sx * (hx - b), sy * hy, sz * (hz - b)), p(sx * (hx - b), sy * (hy - b), sz * hz)]
                    self.triangle(corners if sx * sy * sz > 0 else corners[::-1], uvs)

    def cylinder(self, base, radius, length, strip, axis="y", segments=20, caps=True, cap_strip=None):
        """A cylinder from `base` along `axis`, smooth round the side. U goes round it."""
        def place(angle, along, r):
            c, s = math.cos(angle) * r, math.sin(angle) * r
            offset = {"y": (c, along, s), "x": (along, c, s), "z": (c, s, along)}[axis]
            return (base[0] + offset[0], base[1] + offset[1], base[2] + offset[2])

        def outward(angle):
            c, s = math.cos(angle), math.sin(angle)
            return {"y": (c, 0.0, s), "x": (0.0, c, s), "z": (c, s, 0.0)}[axis]

        # Which way round is outside depends on the axis's handedness.
        flip = axis == "y"
        v0, v1 = strip_v(strip)
        around = 2 * math.pi * radius / KIT_METRES
        for k in range(segments):
            a0, a1 = 2 * math.pi * k / segments, 2 * math.pi * (k + 1) / segments
            corners = [place(a0, 0.0, radius), place(a1, 0.0, radius), place(a1, length, radius), place(a0, length, radius)]
            normals = [outward(a0), outward(a1), outward(a1), outward(a0)]
            u0, u1 = around * k / segments, around * (k + 1) / segments
            uvs = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)]
            if flip:
                corners, normals, uvs = corners[::-1], normals[::-1], uvs[::-1]
            self.quad(corners, uvs, normals)
        if not caps:
            return
        c0, c1 = strip_v(cap_strip or strip)
        middle = (c0 + c1) / 2
        for along, top in ((0.0, False), (length, True)):
            centre = place(0.0, along, 0.0)
            for k in range(segments):
                a0, a1 = 2 * math.pi * k / segments, 2 * math.pi * (k + 1) / segments
                rim = [place(a0, along, radius), place(a1, along, radius)]
                corners = [centre, rim[0], rim[1]] if (top != flip) else [centre, rim[1], rim[0]]
                self.triangle(corners, [(0.1, middle), (0.0, c1), (0.2, c1)])

    def merge(self, other, at=(0.0, 0.0, 0.0), quarter_turn=False):
        """Adds another mesh to this one, moved to `at` and, if asked, turned a quarter about Y
        first. How a sector's dressing becomes one mesh instead of a hundred."""
        start = len(self.positions)
        for position, normal in zip(other.positions, other.normals):
            if quarter_turn:
                position = (position[2], position[1], -position[0])
                normal = (normal[2], normal[1], -normal[0])
            self.positions.append((position[0] + at[0], position[1] + at[1], position[2] + at[2]))
            self.normals.append(normal)
        self.uvs += other.uvs
        self.indices += [start + i for i in other.indices]

    # -- Writing --

    def write(self, name):
        MODELS.mkdir(parents=True, exist_ok=True)
        blob = b"".join(struct.pack("<3f", *p) for p in self.positions)
        blob += b"".join(struct.pack("<3f", *n) for n in self.normals)
        blob += b"".join(struct.pack("<2f", *uv) for uv in self.uvs)
        wide = len(self.positions) > 65535
        index_at = len(blob)
        blob += b"".join(struct.pack("<I" if wide else "<H", i) for i in self.indices)
        blob += b"\0" * (-len(blob) % 4)
        count = len(self.positions)
        lows = [round(min(p[k] for p in self.positions), 5) for k in range(3)]
        highs = [round(max(p[k] for p in self.positions), 5) for k in range(3)]
        document = {
            "asset": {"version": "2.0", "generator": "Ackee make_breachline_art"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": name, "mesh": 0}],
            "meshes": [{"name": name, "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3", "min": lows, "max": highs},
                {"bufferView": 1, "componentType": 5126, "count": count, "type": "VEC3"},
                {"bufferView": 2, "componentType": 5126, "count": count, "type": "VEC2"},
                {"bufferView": 3, "componentType": 5125 if wide else 5123, "count": len(self.indices), "type": "SCALAR"},
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": count * 12, "target": 34962},
                {"buffer": 0, "byteOffset": count * 12, "byteLength": count * 12, "target": 34962},
                {"buffer": 0, "byteOffset": count * 24, "byteLength": count * 8, "target": 34962},
                {"buffer": 0, "byteOffset": index_at, "byteLength": len(self.indices) * (4 if wide else 2), "target": 34963},
            ],
            "buffers": [{"byteLength": len(blob), "uri": "data:application/octet-stream;base64," + base64.b64encode(blob).decode("ascii")}],
        }
        (MODELS / f"{name}.gltf").write_text(json.dumps(document, separators=(",", ":")) + "\n", encoding="utf-8", newline="\n")
        return f"models/{name}.gltf"


# ----- Models made to measure, for the level -------------------------------------------------------

_made = {}


def _tag(size):
    return "x".join(f"{round(v * 100):d}" for v in size)


def box_model(size):
    """A plain box of `size` metres, centred, with UVs in metres for a tiling texture: what the
    ship's decks, walls and ceilings are. The same size twice is the same file."""
    name = f"slab_{_tag(size)}"
    if name not in _made:
        mesh = Mesh()
        mesh.origin = (0.0, -size[1] / 2, 0.0)
        mesh.box((0, 0, 0), size)
        _made[name] = mesh.write(name)
    return _made[name]


def plate_model(size):
    """A thin plate whose +Z face shows the whole of whatever texture it is given: a sign."""
    name = f"plate_{_tag(size)}"
    if name not in _made:
        mesh = Mesh()
        mesh.box((0, 0, 0), size, "dark", 0.0, skip=("+z",))
        hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
        mesh.quad([(-hx, -hy, hz), (hx, -hy, hz), (hx, hy, hz), (-hx, hy, hz)], [(0, 1), (1, 1), (1, 0), (0, 0)])
        _made[name] = mesh.write(name)
    return _made[name]


def pipe_mesh(radius, length, axis):
    """A run of pipe, centred, with a collar every couple of metres where lengths are joined."""
    mesh = Mesh()
    start = {"x": (-length / 2, 0, 0), "y": (0, -length / 2, 0), "z": (0, 0, -length / 2)}[axis]
    mesh.cylinder(start, radius, length, "dark", axis, segments=12, caps=False)
    count = max(1, int(length // 2.5))
    for k in range(count):
        along = -length / 2 + (k + 0.5) * length / count
        at = {"x": (along - 0.06, 0, 0), "y": (0, along - 0.06, 0), "z": (0, 0, along - 0.06)}[axis]
        mesh.cylinder(at, radius * 1.35, 0.12, "edge", axis, segments=12, cap_strip="dark")
    return mesh


# ----- The kit's models --------------------------------------------------------------------------

DOOR_WIDTH, DOOR_HEIGHT, DOOR_DEPTH = 3.5, 3.4, 0.5


def door_mesh():
    """A blast shutter: a dark core with armoured slats bolted across both faces, a hazard sill
    along the bottom edge that is the first thing through the gap as it lifts, a lit slot at eye
    height, and a spine down the middle. Centred, like the box it replaces."""
    mesh = Mesh()
    w, h, d = DOOR_WIDTH, DOOR_HEIGHT, DOOR_DEPTH
    mesh.box((0, 0, 0), (w, h, d * 0.6), "dark", 0.02)
    slats = [(-h / 2 + 0.62, 0.5), (-h / 2 + 1.2, 0.5), (h / 2 - 1.18, 0.62), (h / 2 - 0.42, 0.66)]
    for side in (-1, 1):
        z = side * d * 0.36
        for y, tall in slats:
            for x in (-w / 4 - 0.04, w / 4 + 0.04):
                mesh.box((x, y, z), (w / 2 - 0.22, tall, d * 0.28), "panel", 0.035)
        mesh.box((0, -h / 2 + 0.17, z), (w - 0.04, 0.3, d * 0.3), "hazard", 0.03)
        mesh.box((0, 0.08, z * 1.05), (0.26, h - 0.5, d * 0.26), "dark", 0.04)
        # The lit slot, either side of the spine.
        for x in (-w / 4 - 0.04, w / 4 + 0.04):
            mesh.box((x, -h / 2 + 1.63, side * d * 0.31), (w / 2 - 0.5, 0.1, 0.04), "light", 0.0)
            mesh.box((x, -h / 2 + 1.63, side * d * 0.3), (w / 2 - 0.3, 0.24, 0.05), "rubber", 0.02)
    return mesh


def door_frame_mesh(wall=1.0):
    """What the shutter runs in: two jambs and a header standing proud of the bulkhead on both
    sides, hazard-striped where they face the opening, with a housing over the top that the door
    lifts into and a pair of rams beside it. Centred on the doorway, at deck level."""
    mesh = Mesh()
    half, h = DOOR_WIDTH / 2, DOOR_HEIGHT
    deep = wall + 0.36
    for side in (-1, 1):
        x = side * (half + 0.27)
        mesh.box((x, h / 2 + 0.1, 0), (0.54, h + 0.2, deep), "dark", 0.05)
        # The striped cheek facing into the opening, and a plate on each face of the jamb.
        mesh.box((side * (half + 0.015), h / 2, 0), (0.03, h - 0.1, deep - 0.2), "hazard", 0.0)
        for z in (-1, 1):
            mesh.box((x, h / 2 + 0.1, z * (deep / 2 + 0.01)), (0.34, h - 0.3, 0.04), "panel", 0.015)
            mesh.cylinder((side * (half + 0.66), 0.3, z * (deep / 2 - 0.12)), 0.07, h - 0.2, "edge", "y", 12, cap_strip="dark")
            mesh.cylinder((side * (half + 0.66), 0.0, z * (deep / 2 - 0.12)), 0.1, 1.5, "dark", "y", 12)
    mesh.box((0, h + 0.38, 0), (DOOR_WIDTH + 1.4, 0.56, deep), "dark", 0.05)
    for z in (-1, 1):
        mesh.box((0, h + 0.38, z * (deep / 2 + 0.01)), (DOOR_WIDTH + 0.9, 0.3, 0.04), "hazard", 0.01)
        mesh.box((0, h + 0.05, z * (deep / 2 - 0.06)), (DOOR_WIDTH, 0.06, 0.05), "light", 0.0)
    # The threshold the shutter comes down onto.
    mesh.box((0, 0.015, 0), (DOOR_WIDTH, 0.03, deep), "edge", 0.01)
    return mesh


def console_mesh():
    """A door's console: a pedestal, a sloped head with a screen in it, a keypad below the screen."""
    mesh = Mesh()
    mesh.box((0, 0.04, 0), (0.56, 0.08, 0.46), "dark", 0.02)
    mesh.box((0, 0.5, 0.04), (0.3, 0.9, 0.2), "panel", 0.03)
    mesh.box((0, 1.02, 0), (0.6, 0.3, 0.42), "dark", 0.04)
    # The screen leans back. Built as a quad of its own, since a box cannot lean.
    v0, v1 = strip_v("screen")
    x, y0, y1, z0, z1 = 0.25, 1.0, 1.2, 0.225, 0.12
    mesh.quad([(-x, y0, z0), (x, y0, z0), (x, y1, z1), (-x, y1, z1)], [(0.0, v1), (0.25, v1), (0.25, v0), (0.0, v0)])
    mesh.box((0, 0.93, 0.215), (0.4, 0.08, 0.02), "rubber", 0.005)
    return mesh


def crate_mesh():
    """A cargo crate: plate sides in a frame of angle iron. A metre, which the level scales to the
    0.8 its collider is (and so does the game, when a new run puts the crates back)."""
    mesh = Mesh()
    s = 1.0
    mesh.box((0, 0, 0), (s - 0.07, s - 0.07, s - 0.07), "panel", 0.01)
    rail = 0.11
    for a in (-1, 1):
        for b in (-1, 1):
            offset = (s - rail) / 2
            mesh.box((a * offset, 0, b * offset), (rail, s, rail), "dark", 0.015)
            mesh.box((0, a * offset, b * offset), (s - rail * 2, rail, rail), "dark", 0.015)
            mesh.box((a * offset, b * offset, 0), (rail, rail, s - rail * 2), "dark", 0.015)
    for z in (-1, 1):
        mesh.box((0, 0, z * (s / 2 - 0.03)), (0.42, 0.15, 0.02), "hazard", 0.0)
    return mesh


def barrel_mesh():
    """A fuel drum: two rolling hoops, a rim at each end, and a band that glows the colour of
    what is in it, so that it reads as the thing to shoot from across a room."""
    mesh = Mesh()
    r, h = 0.38, 1.2
    mesh.cylinder((0, -h / 2, 0), r, h, "white", "y", 24, cap_strip="dark")
    for y in (-0.22, 0.22):
        mesh.cylinder((0, y - 0.025, 0), r + 0.018, 0.05, "edge", "y", 24)
    for y in (-h / 2, h / 2 - 0.05):
        mesh.cylinder((0, y, 0), r + 0.012, 0.05, "dark", "y", 24)
    mesh.cylinder((0, -0.05, 0), r + 0.006, 0.1, "light", "y", 24, caps=False)
    mesh.cylinder((0, h / 2 - 0.13, 0), r + 0.004, 0.07, "hazard", "y", 24, caps=False)
    return mesh


def container_meshes():
    """A shipping container, 2.4 by 2.6 by 6 metres, long along Z. Two models, since it is two
    materials: the corrugated skin in metres for the tiling texture, and over it the frame, the
    corner castings and the door furniture from the kit sheet."""
    w, h, l = 2.4, 2.6, 6.0
    skin = Mesh()
    # One tile of the texture is the container's height, so the rust is along the bottom of it
    # and nowhere else.
    skin.tile = h - 0.08
    skin.origin = (0.0, -(h - 0.08) / 2, 0.0)
    skin.box((0, 0, 0), (w - 0.08, h - 0.08, l - 0.08))
    frame = Mesh()
    post = 0.14
    for a in (-1, 1):
        for b in (-1, 1):
            frame.box((a * (w - post) / 2, 0, b * (l - post) / 2), (post, h, post), "dark", 0.0)
            frame.box((a * (w - post) / 2, b * (h - post) / 2, 0), (post, post, l - post * 2), "dark", 0.0)
            frame.box((0, a * (h - post) / 2, b * (l - post) / 2), (w - post * 2, post, post), "dark", 0.0)
            for c in (-1, 1):
                frame.box((a * (w - 0.17) / 2, c * (h - 0.17) / 2, b * (l - 0.17) / 2), (0.19, 0.19, 0.19), "edge", 0.025)
    # The doors, at +Z: four lock rods with their handles, and a seam down the middle.
    z = l / 2
    frame.box((0, 0, z - 0.02), (0.05, h - post * 2, 0.05), "rubber", 0.0)
    for x in (-0.85, -0.35, 0.35, 0.85):
        frame.cylinder((x, -h / 2 + post, z + 0.02), 0.025, h - post * 2, "edge", "y", 8, caps=False)
        frame.box((x, -0.25, z + 0.03), (0.22, 0.06, 0.05), "dark", 0.0)
        for y in (-0.9, 0.9):
            frame.box((x, y, z + 0.02), (0.1, 0.1, 0.05), "dark", 0.0)
    return skin, frame


def pillar_mesh(height=6.0):
    """A crew-deck column: eight-sided, on a plinth, with a collar where it meets the ceiling."""
    mesh = Mesh()
    mesh.box((0, -height / 2 + 0.2, 0), (1.5, 0.4, 1.5), "dark", 0.06)
    mesh.box((0, height / 2 - 0.2, 0), (1.5, 0.4, 1.5), "dark", 0.06)
    mesh.box((0, 0, 0), (1.2, height - 0.8, 1.2), "panel", 0.2, edge="panel")
    mesh.box((0, -height / 2 + 1.3, 0), (1.26, 0.22, 1.26), "hazard", 0.2, edge="hazard")
    for side in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        mesh.box((side[0] * 0.61, 0.6, side[1] * 0.61), (0.08 if side[0] else 0.3, 2.2, 0.08 if side[1] else 0.3), "light", 0.0)
    return mesh


def barrier_mesh():
    """The Spine's barricades: a low armoured wall, thicker at the foot, striped along the top."""
    mesh = Mesh()
    mesh.box((0, -0.45, 0), (4.4, 0.5, 0.7), "dark", 0.05)
    mesh.box((0, 0.1, 0), (4.3, 0.7, 0.46), "panel", 0.05)
    mesh.box((0, 0.575, 0), (4.4, 0.25, 0.56), "hazard", 0.04)
    for x in (-1.6, 0.0, 1.6):
        mesh.box((x, 0.05, 0), (0.18, 0.9, 0.62), "dark", 0.03)
    return mesh


def cover_mesh(wide):
    """The reactor's low cover: the barrier's cousin, in two sizes to go round the core."""
    mesh = Mesh()
    size = (3.2, 0.8) if wide else (0.8, 3.2)
    mesh.box((0, -0.4, 0), (size[0], 0.5, size[1]), "dark", 0.05)
    mesh.box((0, 0.12, 0), (size[0] - 0.14, 0.6, size[1] - 0.14), "panel", 0.05)
    mesh.box((0, 0.53, 0), (size[0], 0.24, size[1]), "hazard", 0.04)
    return mesh


def planter_mesh():
    """The crew deck's planters: a trough with a lip, for the glowing bed the level puts in it."""
    mesh = Mesh()
    mesh.box((0, -0.05, 0), (3.0, 0.8, 1.4), "panel", 0.06)
    mesh.box((0, 0.4, 0), (3.1, 0.1, 1.5), "dark", 0.03)
    mesh.box((0, -0.41, 0), (3.06, 0.08, 1.46), "dark", 0.02)
    return mesh


def lamp_mesh():
    """A ceiling fixture: a housing with a lip, for the glowing panel the level hangs in it."""
    mesh = Mesh()
    mesh.box((0, 0.06, 0), (2.8, 0.2, 1.4), "dark", 0.04)
    for x in (-1.32, 1.32):
        mesh.box((x, -0.06, 0), (0.12, 0.16, 1.3), "vent", 0.02)
    for z in (-0.62, 0.62):
        mesh.box((0, -0.06, z), (2.5, 0.16, 0.1), "edge", 0.02)
    return mesh


def make_models():
    """The models that have to be files of their own, because the game moves them: the door
    slides, and crates and barrels are knocked about. Everything that stands still is merged by
    the level into a mesh or two a sector, which is a few hundred fewer things to draw."""
    door_mesh().write("door")
    crate_mesh().write("crate")
    barrel_mesh().write("barrel")


def main():
    make_deck()
    make_hull()
    make_ceiling()
    make_container_texture()
    make_kit()
    make_signs()
    make_decals()
    make_models()
    textures = len(list(TEXTURES.glob("*.png"))) + len(list(DECALS.glob("*.png")))
    print(f"wrote {textures} images and {len(list(MODELS.glob('*.gltf')))} models under {ASSETS.relative_to(ROOT)}")



if __name__ == "__main__":
    main()
