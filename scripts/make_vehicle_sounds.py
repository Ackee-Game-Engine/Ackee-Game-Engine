#!/usr/bin/env python3
"""Synthesizes the buggy's sounds (Phase 46b) into samples/terrain_assets/sounds, so the sample
ships no recorded audio.

    python scripts/make_vehicle_sounds.py

The engine's drone, the tyres rolling and skidding (each a whole number of periods long, so it
loops without a click) and the thump of landing. Seeded, so a rerun writes the same bytes;
FLAC through `make_impact_sounds.write_flac`, since `samples/**/*.wav` goes to Git LFS.
"""

import math
import random
from pathlib import Path

from make_impact_sounds import RATE, render, write_flac

OUT = Path(__file__).resolve().parent.parent / "samples" / "terrain_assets" / "sounds"


def normalize(samples, level):
    peak = max(1e-6, max(abs(s) for s in samples))
    return [int(max(-1.0, min(1.0, s / peak * level)) * 32767) for s in samples]


def engine(seconds=1.0, base=55.0):
    """A drone: a base note and its harmonics, with a little firing roughness."""
    rng = random.Random(46)
    out = []
    for i in range(int(RATE * seconds)):
        t = i / RATE
        s = sum(math.sin(2.0 * math.pi * base * k * t) / k for k in (1, 2, 3, 4, 6))
        s += 0.15 * rng.uniform(-1.0, 1.0)
        out.append(s)
    return normalize(out, 0.7)


def noise_loop(seconds, seed, cutoff, level):
    """Low-passed noise, faded into its own start over its last tenth so it loops."""
    rng = random.Random(seed)
    alpha = 1.0 - math.exp(-2.0 * math.pi * cutoff / RATE)
    state = 0.0
    count = int(RATE * seconds)
    raw = []
    for _ in range(count):
        state += alpha * (rng.uniform(-1.0, 1.0) - state)
        raw.append(state)
    fade = count // 10
    out = raw[: count - fade]
    for i in range(fade):
        f = i / fade
        out[i] = out[i] * f + raw[count - fade + i] * (1.0 - f)
    return normalize(out, level)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    # 55 Hz for one second is a whole number of periods.
    write_flac(OUT / "engine.flac", engine())
    write_flac(OUT / "tyres_roll.flac", noise_loop(1.2, 61, 900, 0.6))
    write_flac(OUT / "tyres_skid.flac", noise_loop(0.8, 62, 4200, 0.7))
    write_flac(OUT / "land.flac", render(0.35, 63, 1200, 60, 14.0))


if __name__ == "__main__":
    main()
