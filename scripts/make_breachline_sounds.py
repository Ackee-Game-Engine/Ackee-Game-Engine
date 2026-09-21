#!/usr/bin/env python3
"""Synthesizes Breachline's sound effects, so the sample ships no recorded audio.

    python scripts/make_breachline_sounds.py

Everything is made of sine sweeps, filtered noise and envelopes, seeded, so a rerun writes the
same bytes.
"""

import math
import random
import struct
import wave
from pathlib import Path

RATE = 44100
OUT = Path(__file__).resolve().parent.parent / "samples" / "breachline_assets" / "sounds"


def render(seconds, sample):
    count = int(RATE * seconds)
    return [sample(i / RATE, i / count) for i in range(count)]


def write(name, samples, gain=0.9):
    peak = max(1e-6, max(abs(s) for s in samples))
    scale = gain / peak
    with wave.open(str(OUT / f"{name}.wav"), "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(b"".join(struct.pack("<h", int(max(-1.0, min(1.0, s * scale)) * 32767)) for s in samples))


class Noise:
    """White noise through a one-pole low pass."""

    def __init__(self, seed, cutoff):
        self.random = random.Random(seed)
        self.alpha = 1.0 - math.exp(-2.0 * math.pi * cutoff / RATE)
        self.state = 0.0

    def next(self):
        self.state += self.alpha * (self.random.uniform(-1.0, 1.0) - self.state)
        return self.state


def sweep(t, start, end, seconds):
    """The phase of a sine whose pitch slides from `start` to `end` over `seconds`."""
    k = (end - start) / seconds
    return 2.0 * math.pi * (start * t + 0.5 * k * t * t)


def main():
    OUT.mkdir(parents=True, exist_ok=True)

    n = Noise(1, 5000)
    write("carbine", render(0.16, lambda t, u: (math.sin(sweep(t, 900, 180, 0.16)) * 0.7 + n.next() * 0.8) * math.exp(-u * 7)))
    n = Noise(2, 2600)
    write("scatter", render(0.4, lambda t, u: (math.sin(sweep(t, 220, 50, 0.4)) * 0.9 + n.next() * 1.4) * math.exp(-u * 6)))
    n = Noise(3, 8000)
    write("lance", render(0.7, lambda t, u: (math.sin(sweep(t, 2400, 120, 0.7)) * 0.6 + math.sin(sweep(t, 1207, 60, 0.7)) * 0.5 + n.next() * 0.3) * math.exp(-u * 4)))
    write("bolt", render(0.22, lambda t, u: math.sin(sweep(t, 520, 1400, 0.22)) * math.exp(-u * 5) * (0.6 + 0.4 * math.sin(t * 190))))
    n = Noise(4, 9000)
    write("hit", render(0.07, lambda t, u: (n.next() + math.sin(t * 2 * math.pi * 1800) * 0.5) * math.exp(-u * 8)), gain=0.6)
    n = Noise(5, 3000)
    write("kill", render(0.35, lambda t, u: (math.sin(sweep(t, 700, 90, 0.35)) + n.next() * 0.9) * math.exp(-u * 5)))
    n = Noise(6, 900)
    write("boom", render(1.0, lambda t, u: (n.next() * 2.2 + math.sin(sweep(t, 110, 28, 1.0)) * 1.2) * math.exp(-u * 4.5)))
    write("pickup", render(0.28, lambda t, u: (math.sin(t * 2 * math.pi * (660 if u < 0.45 else 990)) + 0.3 * math.sin(t * 2 * math.pi * 1980)) * math.exp(-u * 3) * min(1.0, u * 40)))
    n = Noise(7, 700)
    write("door", render(0.9, lambda t, u: (n.next() * 1.5 + math.sin(sweep(t, 70, 140, 0.9)) * 0.8) * math.sin(math.pi * u) ** 0.6))
    n = Noise(8, 1500)
    write("hurt", render(0.25, lambda t, u: (math.sin(sweep(t, 300, 110, 0.25)) + n.next() * 0.8) * math.exp(-u * 5)))
    n = Noise(9, 6000)
    write("shield", render(0.45, lambda t, u: (math.sin(sweep(t, 1800, 260, 0.45)) * 0.8 + n.next() * 0.5) * math.exp(-u * 4)))
    write("click", render(0.05, lambda t, u: math.sin(t * 2 * math.pi * 1300) * math.exp(-u * 6)), gain=0.5)
    write("hover", render(0.03, lambda t, u: math.sin(t * 2 * math.pi * 2100) * math.exp(-u * 5)), gain=0.25)
    n = Noise(10, 4000)
    write("reload", render(0.4, lambda t, u: n.next() * (math.exp(-((u - 0.15) * 22) ** 2) + math.exp(-((u - 0.75) * 22) ** 2)) + math.sin(t * 2 * math.pi * 320) * 0.4 * math.exp(-((u - 0.75) * 16) ** 2)), gain=0.6)
    write("empty", render(0.06, lambda t, u: math.sin(t * 2 * math.pi * 240) * math.exp(-u * 7)), gain=0.5)
    write("beep", render(0.09, lambda t, u: math.sin(t * 2 * math.pi * 1760) * min(1.0, u * 30) * min(1.0, (1 - u) * 30)), gain=0.5)

    def chord(notes, seconds, step):
        def sample(t, u):
            total = 0.0
            for index, pitch in enumerate(notes):
                local = t - index * step
                if local >= 0.0:
                    total += math.sin(local * 2 * math.pi * pitch) * math.exp(-local * 3.0)
            return total * min(1.0, (1 - u) * 8)
        return render(seconds, sample)

    write("checkpoint", chord([523.25, 659.25, 783.99], 0.9, 0.11), gain=0.6)
    write("win", chord([392.0, 523.25, 659.25, 783.99, 1046.5], 2.0, 0.16), gain=0.7)
    write("lose", chord([392.0, 311.13, 261.63, 196.0], 1.8, 0.22), gain=0.7)
    n = Noise(11, 500)
    write("warden", render(1.6, lambda t, u: (math.sin(sweep(t, 55, 38, 1.6)) * (1.0 + 0.5 * math.sin(t * 40)) + n.next() * 0.8) * math.sin(math.pi * u)))
    # Moving about, and the things a player does besides shooting.
    n = Noise(12, 1100)
    write("step", render(0.09, lambda t, u: (n.next() * 1.6 + math.sin(sweep(t, 140, 70, 0.09)) * 0.7) * math.exp(-u * 7) * min(1.0, u * 60)), gain=0.45)
    n = Noise(13, 800)
    write("land", render(0.22, lambda t, u: (n.next() * 1.8 + math.sin(sweep(t, 120, 45, 0.22))) * math.exp(-u * 6)), gain=0.6)
    n = Noise(14, 3200)
    write("dash", render(0.3, lambda t, u: (n.next() * 1.3 * math.sin(math.pi * u) ** 1.5 + math.sin(sweep(t, 300, 900, 0.3)) * 0.25 * (1 - u))), gain=0.55)
    n = Noise(15, 2400)
    write("melee", render(0.2, lambda t, u: n.next() * math.sin(math.pi * min(1.0, u * 1.6)) ** 2 + math.sin(sweep(t, 500, 160, 0.2)) * 0.3 * math.exp(-u * 4)), gain=0.6)
    write("crit", render(0.16, lambda t, u: (math.sin(t * 2 * math.pi * 2640) + 0.6 * math.sin(t * 2 * math.pi * 3960)) * math.exp(-u * 6) * min(1.0, u * 80)), gain=0.5)
    write("recharge", render(0.6, lambda t, u: math.sin(sweep(t, 260, 880, 0.6)) * math.sin(math.pi * u) * (0.7 + 0.3 * math.sin(t * 60))), gain=0.4)
    write("scrap", render(0.14, lambda t, u: (math.sin(t * 2 * math.pi * 1320) + 0.4 * math.sin(t * 2 * math.pi * 1980)) * math.exp(-u * 5) * min(1.0, u * 50)), gain=0.45)
    write("chain", render(0.2, lambda t, u: math.sin(t * 2 * math.pi * (880 if u < 0.5 else 1174.66)) * math.exp(-u * 3) * min(1.0, u * 50)), gain=0.4)
    print(f"wrote {len(list(OUT.glob('*.wav')))} sounds to {OUT}")


if __name__ == "__main__":
    main()
