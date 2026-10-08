#!/usr/bin/env python3
"""Draws the flipbook sheets Blaster's and the night market's effects play (Phase 41), so the
samples ship no painted textures.

    python scripts/make_effect_sheets.py

A puff of smoke that swells and thins over eight frames (four by two), from seeded value
noise, white with the shape in its alpha so an emitter's colour tints it. The files are TGA
rather than PNG: `samples/**/*.png` goes to Git LFS, and these few kilobytes have no need of
it. A rerun writes the same bytes.
"""

import math
import random
import struct
from pathlib import Path

SAMPLES = Path(__file__).resolve().parent.parent / "samples"
OUTPUTS = [
    SAMPLES / "blaster_assets" / "textures" / "smoke_sheet.tga",
    SAMPLES / "lights_assets" / "textures" / "smoke_sheet.tga",
]
CELL = 64
COLUMNS, ROWS = 4, 2
FRAMES = COLUMNS * ROWS


def lattice(seed, size):
    rng = random.Random(seed)
    return [[rng.random() for _ in range(size)] for _ in range(size)]


def smooth(t):
    return t * t * (3.0 - 2.0 * t)


def value_noise(grid, x, y):
    """Bilinear value noise on a wrapping lattice, x and y in lattice cells."""
    size = len(grid)
    x0, y0 = int(math.floor(x)), int(math.floor(y))
    fx, fy = smooth(x - x0), smooth(y - y0)
    a = grid[y0 % size][x0 % size]
    b = grid[y0 % size][(x0 + 1) % size]
    c = grid[(y0 + 1) % size][x0 % size]
    d = grid[(y0 + 1) % size][(x0 + 1) % size]
    return (a + (b - a) * fx) + ((c + (d - c) * fx) - (a + (b - a) * fx)) * fy


def puff(frame, u, v, octaves):
    """Alpha of a puff at frame `frame` (0 to 1 over its life) and cell position u, v (-1 to 1)."""
    radius = 0.45 + 0.45 * frame
    # Billows: the edge pushed in and out by noise that drifts up as it ages.
    angle = math.atan2(v, u)
    # Around the circle once is exactly one period of the 16-cell lattice, so there is no seam.
    around = (angle / math.tau + 0.5) * 16.0
    billow = sum(
        value_noise(grid, around, frame * 2.0 + i) / (i + 1)
        for i, grid in enumerate(octaves[:2])
    )
    edge = radius * (0.8 + 0.3 * billow)
    distance = math.hypot(u, v)
    shape = max(0.0, 1.0 - distance / max(edge, 1e-3))
    shape = smooth(min(shape * 1.6, 1.0))
    # Inside, wisps that open into holes as it thins.
    detail = sum(
        value_noise(grid, (u + 1.0) * 3.0 * (i + 1) + frame, (v + 1.0) * 3.0 * (i + 1) - frame * 1.5)
        / (i + 1)
        for i, grid in enumerate(octaves)
    ) / 1.83
    density = (1.0 - 0.75 * frame) * (0.55 + 0.6 * detail)
    return max(0.0, min(1.0, shape * density))


def sheet():
    octaves = [lattice(41 + i, 16) for i in range(3)]
    width, height = CELL * COLUMNS, CELL * ROWS
    pixels = bytearray()
    for y in range(height):
        for x in range(width):
            column, row = x // CELL, y // CELL
            index = row * COLUMNS + column
            frame = index / (FRAMES - 1)
            u = ((x % CELL) + 0.5) / CELL * 2.0 - 1.0
            v = ((y % CELL) + 0.5) / CELL * 2.0 - 1.0
            alpha = round(puff(frame, u, v, octaves) * 255)
            # BGRA, white: the emitter's colour tints it.
            pixels += bytes((255, 255, 255, alpha))
    # Uncompressed true colour, 32 bits, eight of them alpha, rows from the top.
    header = struct.pack("<BBBHHBHHHHBB", 0, 0, 2, 0, 0, 0, 0, 0, width, height, 32, 0x28)
    return header + bytes(pixels)


def main():
    data = sheet()
    for out in OUTPUTS:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(data)
        print(f"wrote {out.relative_to(SAMPLES.parent)} ({len(data)} bytes)")


if __name__ == "__main__":
    main()
