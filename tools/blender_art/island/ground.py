"""The island's ground, in Python: the same arithmetic as
`crates/ackee_engine/examples/make_terrain_assets/island.rs`, so the dressing can be stood on it.

`height_at(x, z)` is metres above the terrain's base at a point in the terrain's space (the
middle of the island is the origin, and the level puts the island there, so it is also a height
in the world). The Rust works in 32-bit floats and this in 64-bit, which moves a height by a few
hundredths of a millimetre at most; the terrain the engine draws is a 16-bit quantisation of it
on a 1.95 m grid besides, so everything placed from here is sunk a little into the ground.

    python -I tools/blender_art/island/ground.py   # prints the survey the placements came from
"""

from __future__ import annotations

import math

TILES = 8
WORLD_SIZE = 2000.0
HEIGHT_SCALE = 140.0
SEA_LEVEL = 12.0
SHORE = 760.0
CELL_RESOLUTION = 128
VERTICES = TILES * CELL_RESOLUTION + 1
STEP = WORLD_SIZE / (VERTICES - 1)
LAYER_NAMES = ["sand", "grass", "dirt", "rock"]

M64 = (1 << 64) - 1


def _mix(value: int) -> int:
    value = (value + 0x9E3779B97F4A7C15) & M64
    value = ((value ^ (value >> 30)) * 0xBF58476D1CE4E5B9) & M64
    value = ((value ^ (value >> 27)) * 0x94D049BB133111EB) & M64
    return value ^ (value >> 31)


def _unit(value: int) -> float:
    return (value >> 40) / 16777216.0


def _lattice(x: float, z: float) -> float:
    # `x as i64 as u64`: truncation toward zero, then two's complement.
    xi = int(x) & M64
    zi = int(z) & M64
    key = ((xi * 0x9E3779B97F4A7C15) & M64) ^ ((zi * 0xC2B2AE3D27D4EB4F) & M64)
    return _unit(_mix(key))


def _noise(x: float, z: float) -> float:
    x0, z0 = math.floor(x), math.floor(z)
    fx, fz = x - x0, z - z0
    sx, sz = fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz)
    c00 = _lattice(x0, z0)
    c10 = _lattice(x0 + 1.0, z0)
    c01 = _lattice(x0, z0 + 1.0)
    c11 = _lattice(x0 + 1.0, z0 + 1.0)
    top = c00 + (c10 - c00) * sx
    bottom = c01 + (c11 - c01) * sx
    return top + (bottom - top) * sz


def _fbm(x: float, z: float, octaves: int) -> float:
    total = amp_sum = 0.0
    amp, freq = 1.0, 1.0
    for _ in range(octaves):
        total += amp * _noise(x * freq, z * freq)
        amp_sum += amp
        amp *= 0.5
        freq *= 2.0
    return total / amp_sum


def smoothstep(e0: float, e1: float, x: float) -> float:
    if abs(e1 - e0) < 1e-6:
        return 0.0 if x < e0 else 1.0
    t = min(max((x - e0) / (e1 - e0), 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


def height_at(x: float, z: float) -> float:
    radius = math.sqrt(x * x + z * z)
    wobble = 150.0 * (_fbm(x * 0.0015, z * 0.0015, 3) - 0.5)
    inland = min(max((SHORE + wobble - radius) / SHORE, -1.0), 1.0)
    hills = _fbm(x * 0.0045, z * 0.0045, 5)
    detail = _fbm(x * 0.02, z * 0.02, 3) - 0.5
    land = smoothstep(0.0, 0.8, inland)
    return ((SEA_LEVEL - 8.0) + 26.0 * smoothstep(-0.28, 0.1, inland)
            + 94.0 * land ** 1.6 * (0.45 + 0.55 * hills) + 5.0 * land * detail)


def slope_at(x: float, z: float) -> float:
    dx = (height_at(x + STEP, z) - height_at(x - STEP, z)) / (2.0 * STEP)
    dz = (height_at(x, z + STEP) - height_at(x, z - STEP)) / (2.0 * STEP)
    return math.degrees(math.atan(math.sqrt(dx * dx + dz * dz)))


def gradient_at(x: float, z: float) -> tuple[float, float]:
    """Which way the ground falls: d(height)/dx and d(height)/dz."""
    dx = (height_at(x + STEP, z) - height_at(x - STEP, z)) / (2.0 * STEP)
    dz = (height_at(x, z + STEP) - height_at(x, z - STEP)) / (2.0 * STEP)
    return dx, dz


def ground_kind(x: float, z: float) -> str:
    height = height_at(x, z)
    slope = slope_at(x, z)
    patch = _fbm(x * 0.03, z * 0.03, 2)
    sand = smoothstep(SEA_LEVEL + 6.0, SEA_LEVEL - 2.0, height)
    rock = max(smoothstep(30.0, 42.0, slope), smoothstep(86.0, 108.0, height))
    dirt = smoothstep(19.0, 30.0, slope) * (1.0 - rock) + 0.25 * patch * (1.0 - sand)
    grass = max(1.0 - max(sand, rock), 0.0) * (0.75 + 0.5 * patch)
    weights = [sand, grass, dirt, rock]
    return LAYER_NAMES[max(range(4), key=lambda i: weights[i])]


def ground_min(x: float, z: float, radius: float) -> float:
    """The lowest ground under a footprint: a prop stood at this height has no corner in the
    air."""
    lowest = height_at(x, z)
    for k in range(8):
        a = math.tau * k / 8
        lowest = min(lowest, height_at(x + radius * math.cos(a), z + radius * math.sin(a)))
    return lowest


def survey() -> None:
    best = (-1.0, 0.0, 0.0)
    for gz in range(-500, 501, 10):
        for gx in range(-500, 501, 10):
            h = height_at(gx, gz)
            if h > best[0]:
                best = (h, gx, gz)
    print(f"highest ground on a 10 m grid: {best[0]:.2f} m at ({best[1]}, {best[2]})")
    for z in range(860, 960, 5):
        print(f"  (0, {z}): {height_at(0.0, z):.2f} m {ground_kind(0.0, z)}")


if __name__ == "__main__":
    survey()
