"""The starter pack's textures (Phase 91d), painted by arithmetic.

Every map the starter pack's materials name is written here, into
`samples/starter_assets/textures/`, from fixed seeds: a prototype grid, concrete, brick, wooden
planks, painted metal, grass, dirt, bark, leaves, rock and a range target. Nothing is downloaded,
scanned or photographed, and running it again on the pinned versions (the villa's README lists
them) writes the same bytes. Everything it writes is CC0 (`samples/starter_assets/LICENSES.md`).

    python tools/blender_art/starter/textures.py [name ...]

The maps are 256 texels square: the pack is for starting a game, and it stays small enough that
`ackee new --template` can copy it into every new project. The noise, normal and colour helpers
are the villa's (`tools/blender_art/villa/textures.py`).
"""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "samples" / "starter_assets" / "textures"

_spec = importlib.util.spec_from_file_location("villa_textures", HERE.parent / "villa" / "textures.py")
vt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vt)

rng = vt.rng
spectral = vt.spectral
blur_periodic = vt.blur_periodic
normal_map = vt.normal_map
to_u8 = vt.to_u8
colour = vt.colour

N = 256


def save(name: str, data: np.ndarray) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    Image.fromarray(to_u8(data), "RGB").save(OUT / name, optimize=False, compress_level=9)
    print(f"wrote {name} ({(OUT / name).stat().st_size // 1024} KiB)")


def norm01(a: np.ndarray) -> np.ndarray:
    return (a - a.min()) / max(a.max() - a.min(), 1e-9)


def grid() -> None:
    """The prototype grid: a mid grey with a line every quarter and a heavier one round the
    edge, so a plane with `uv_repeat` set to its size in metres shows metres."""
    shade = np.full((N, N), 0.32)
    fine = spectral(N, 11, 2.0, low=2, high=32)
    shade = shade * (0.94 + 0.12 * fine)
    y, x = np.mgrid[0:N, 0:N]
    quarter = ((x % 64) < 2) | ((y % 64) < 2)
    edge = (x < 4) | (y < 4) | (x >= N - 4) | (y >= N - 4)
    shade = np.where(quarter, 0.55, shade)
    rgb = colour((0.9, 0.9, 0.92), shade)
    edge_rgb = colour((1.0, 0.55, 0.15), np.full((N, N), 0.75))
    rgb = np.where(edge[..., None], edge_rgb, rgb)
    save("grid.png", rgb)


def concrete() -> None:
    """Cast concrete: grey, mottled where it cured unevenly, with pores and a few hairline
    cracks."""
    broad = spectral(N, 21, 2.3, low=1, high=12)
    fine = spectral(N, 22, 1.4, low=8, high=128)
    pores = (spectral(N, 23, 0.6, low=40, high=128) > 0.82).astype(float)
    crack = np.abs(spectral(N, 24, 2.6, low=1, high=10) - 0.5) < 0.008
    height = 0.6 * broad + 0.3 * fine - 0.25 * pores - 0.2 * crack
    shade = 0.42 + 0.16 * broad + 0.08 * fine - 0.1 * pores - 0.12 * crack
    save("concrete_albedo.png", colour((0.82, 0.8, 0.77), shade))
    save("concrete_normal.png", normal_map(norm01(height), 2.5))


def brick() -> None:
    """Red brick in a running bond: eight courses and four bricks a course in the image, each
    brick a little different, in a pale mortar."""
    rows, cols = 8, 4
    y, x = np.mgrid[0:N, 0:N].astype(float)
    course = np.floor(y / (N / rows))
    offset = (course % 2) * (N / cols / 2)
    bx = (x + offset) % N
    brick_index = np.floor(bx / (N / cols)) + course * cols
    u = (bx % (N / cols)) / (N / cols)
    v = (y % (N / rows)) / (N / rows)
    mortar = (u < 0.05) | (u > 0.95) | (v < 0.08) | (v > 0.92)
    r = rng(31)
    tint = r.uniform(0.75, 1.15, size=rows * cols)[brick_index.astype(int) % (rows * cols)]
    grain = spectral(N, 32, 1.5, low=4, high=96)
    shade = np.where(mortar, 0.55 + 0.1 * grain, (0.28 + 0.1 * grain) * tint)
    brick_rgb = colour((0.75, 0.32, 0.22), shade)
    mortar_rgb = colour((0.78, 0.75, 0.68), shade)
    save("brick_albedo.png", np.where(mortar[..., None], mortar_rgb, brick_rgb))
    height = np.where(mortar, 0.1, 0.7 + 0.2 * grain)
    save("brick_normal.png", normal_map(blur_periodic(height, 1.0), 3.0))


def planks() -> None:
    """Pine planks running across, four in the image, the grain along them: what the crates are
    nailed from."""
    boards = 4
    y, x = np.mgrid[0:N, 0:N].astype(float)
    board = np.floor(y / (N / boards))
    v = (y % (N / boards)) / (N / boards)
    gap = (v < 0.04) | (v > 0.96)
    streaks = spectral(N, 41, 1.8, low=1, high=48, aspect=1.0)
    streaks = blur_periodic(np.roll(streaks, 0, axis=1), 0.5)
    rings = 0.5 + 0.5 * np.sin((y * 0.9 + streaks * 40.0 + board * 13.0) * 0.6)
    r = rng(42)
    tint = r.uniform(0.85, 1.12, size=boards)[board.astype(int) % boards]
    shade = (0.45 + 0.12 * rings + 0.1 * streaks) * tint
    shade = np.where(gap, 0.12, shade)
    save("planks_albedo.png", colour((0.78, 0.55, 0.32), shade))
    height = np.where(gap, 0.0, 0.7 + 0.1 * rings)
    save("planks_normal.png", normal_map(blur_periodic(height, 0.8), 2.5))


def metal() -> None:
    """Painted steel: a red coat worn through to bare metal at the scratches and the rims."""
    broad = spectral(N, 51, 2.2, low=1, high=10)
    scratches = spectral(N, 52, 1.0, low=16, high=128) > 0.86
    wear = (broad > 0.72) | scratches
    paint = colour((0.6, 0.12, 0.08), 0.55 + 0.15 * broad)
    bare = colour((0.6, 0.6, 0.62), 0.6 + 0.2 * spectral(N, 53, 1.2, low=8, high=64))
    save("metal_albedo.png", np.where(wear[..., None], bare, paint))


def grass() -> None:
    """Short grass seen from above: blades as streaky high-frequency noise over patches of
    lighter and darker green."""
    patches = spectral(N, 61, 2.4, low=1, high=8)
    blades = spectral(N, 62, 0.8, low=32, high=128)
    shade = 0.35 + 0.18 * patches + 0.22 * blades
    rgb = colour((0.34, 0.6, 0.18), shade)
    dry = colour((0.62, 0.58, 0.3), shade)
    mix = np.clip((patches - 0.62) * 4.0, 0.0, 1.0)[..., None]
    save("grass_albedo.png", rgb * (1.0 - mix) + dry * mix)


def dirt() -> None:
    """Packed earth with pebbles."""
    broad = spectral(N, 71, 2.2, low=1, high=12)
    fine = spectral(N, 72, 1.2, low=16, high=128)
    pebbles = spectral(N, 73, 0.4, low=20, high=64) > 0.8
    shade = 0.36 + 0.14 * broad + 0.12 * fine + 0.18 * pebbles
    save("dirt_albedo.png", colour((0.5, 0.38, 0.26), shade))


def bark() -> None:
    """Pine bark: deep vertical furrows between plates."""
    y, x = np.mgrid[0:N, 0:N].astype(float)
    plates = spectral(N, 81, 2.0, low=2, high=24)
    furrows = 0.5 + 0.5 * np.sin(x * (2 * np.pi * 8 / N) + plates * 6.0)
    height = 0.6 * furrows + 0.4 * plates
    shade = 0.22 + 0.25 * height
    save("bark_albedo.png", colour((0.45, 0.32, 0.22), shade))
    save("bark_normal.png", normal_map(norm01(height), 3.0))


def leaves() -> None:
    """Pine needles in clumps, dark and blue-green."""
    clumps = spectral(N, 91, 1.8, low=4, high=32)
    needles = spectral(N, 92, 0.6, low=48, high=128)
    shade = 0.2 + 0.25 * clumps + 0.18 * needles
    save("leaves_albedo.png", colour((0.2, 0.42, 0.24), shade))


def rock() -> None:
    """Weathered granite: grey with lichen and dark flecks."""
    broad = spectral(N, 101, 2.4, low=1, high=10)
    fine = spectral(N, 102, 1.3, low=8, high=128)
    flecks = spectral(N, 103, 0.5, low=48, high=128) > 0.84
    lichen = np.clip((spectral(N, 104, 2.2, low=2, high=16) - 0.66) * 5.0, 0.0, 1.0)
    shade = 0.4 + 0.15 * broad + 0.12 * fine - 0.18 * flecks
    stone = colour((0.62, 0.6, 0.57), shade)
    green = colour((0.55, 0.6, 0.35), shade)
    save("rock_albedo.png", stone * (1.0 - lichen[..., None]) + green * lichen[..., None])
    save("rock_normal.png", normal_map(norm01(0.7 * broad + 0.3 * fine), 3.0))


def target() -> None:
    """A range target's face: rings of red and cream on a board, the whole image one face."""
    y, x = np.mgrid[0:N, 0:N].astype(float)
    cx, cy = (N - 1) / 2.0, (N - 1) / 2.0
    radius = np.hypot(x - cx, y - cy) / (N / 2.0)
    ring = np.floor(radius * 5.0)
    grain = spectral(N, 111, 1.5, low=4, high=64)
    red = colour((0.75, 0.1, 0.08), 0.6 + 0.1 * grain)
    cream = colour((0.92, 0.88, 0.76), 0.75 + 0.1 * grain)
    board = colour((0.6, 0.45, 0.3), 0.5 + 0.15 * grain)
    face = np.where((ring % 2 == 0)[..., None], red, cream)
    save("target_albedo.png", np.where((radius > 0.98)[..., None], board, face))


ALL = {
    "grid": grid,
    "concrete": concrete,
    "brick": brick,
    "planks": planks,
    "metal": metal,
    "grass": grass,
    "dirt": dirt,
    "bark": bark,
    "leaves": leaves,
    "rock": rock,
    "target": target,
}


if __name__ == "__main__":
    wanted = sys.argv[1:] or list(ALL)
    for name in wanted:
        ALL[name]()
