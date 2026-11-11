"""The starter pack's sounds (Phase 91d), synthesised.

Every sound the templates play is made here from oscillators, filtered noise and envelopes, into
`samples/starter_assets/sounds/`: footsteps and a jump, a rifle shot, a reload, a hit, a target
going down, a pickup, a sword swing, a hurt grunt, an enemy going, a horn for a round or a wave,
a UI click, and two loops (a campfire and wind). Nothing is recorded or downloaded; the noise has
fixed seeds, so running it again writes the same bytes. Everything it writes is CC0
(`samples/starter_assets/LICENSES.md`).

    python tools/blender_art/starter/sounds.py [name ...]

Mono, 16-bit, 22,050 Hz: plenty for effects, and small enough for every new project to carry.
The loops' ends are cross-faded into their starts so they repeat without a click.
"""

from __future__ import annotations

import sys
import wave
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "samples" / "starter_assets" / "sounds"
RATE = 22050


def rng(seed: int) -> np.random.Generator:
    return np.random.Generator(np.random.PCG64(seed))


def t_axis(seconds: float) -> np.ndarray:
    return np.arange(int(seconds * RATE)) / RATE


def envelope(t: np.ndarray, attack: float, decay: float) -> np.ndarray:
    """Up over `attack` seconds, then down exponentially with time constant `decay`."""
    up = np.clip(t / max(attack, 1e-6), 0.0, 1.0)
    return up * np.exp(-np.maximum(t - attack, 0.0) / decay)


def lowpass(x: np.ndarray, cutoff) -> np.ndarray:
    """A one-pole low-pass at `cutoff` hertz (a number, or one per sample for a sweep)."""
    a = np.broadcast_to(np.exp(-2.0 * np.pi * np.asarray(cutoff, dtype=float) / RATE), x.shape)
    y = np.empty_like(x)
    acc = 0.0
    for i, v in enumerate(x):
        acc = (1.0 - a[i]) * v + a[i] * acc
        y[i] = acc
    return y


def highpass(x: np.ndarray, cutoff: float) -> np.ndarray:
    return x - lowpass(x, cutoff)


def noise(seconds: float, seed: int) -> np.ndarray:
    return rng(seed).uniform(-1.0, 1.0, size=int(seconds * RATE))


def sweep(t: np.ndarray, f0: float, f1: float, shape: str = "sine") -> np.ndarray:
    """An oscillator gliding exponentially from `f0` to `f1` hertz over `t`."""
    span = t[-1] if len(t) > 1 else 1.0
    freq = f0 * (f1 / f0) ** (t / span)
    phase = 2.0 * np.pi * np.cumsum(freq) / RATE
    if shape == "square":
        return np.sign(np.sin(phase))
    if shape == "saw":
        return 2.0 * ((phase / (2.0 * np.pi)) % 1.0) - 1.0
    return np.sin(phase)


def save(name: str, x: np.ndarray, peak: float = 0.8) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    x = x / max(np.max(np.abs(x)), 1e-9) * peak
    data = np.round(np.clip(x, -1.0, 1.0) * 32767.0).astype("<i2")
    with wave.open(str(OUT / name), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(data.tobytes())
    print(f"wrote {name} ({(OUT / name).stat().st_size // 1024} KiB)")


def loop(x: np.ndarray, fade: float) -> np.ndarray:
    """Cross-fades the last `fade` seconds into the first, so the result loops seamlessly."""
    n = int(fade * RATE)
    head, body, tail = x[:n], x[n:-n], x[-n:]
    ramp = np.linspace(0.0, 1.0, n)
    return np.concatenate([tail * (1.0 - ramp) + head * ramp, body])


def jump() -> None:
    t = t_axis(0.22)
    save("jump.wav", sweep(t, 220.0, 520.0) * envelope(t, 0.005, 0.08), 0.6)


def step() -> None:
    t = t_axis(0.12)
    thump = lowpass(noise(0.12, 2), 500.0) * envelope(t, 0.002, 0.03)
    grit = highpass(noise(0.12, 3), 2500.0) * envelope(t, 0.001, 0.015) * 0.3
    save("step.wav", thump + grit, 0.5)


def shoot() -> None:
    t = t_axis(0.35)
    crack = highpass(noise(0.35, 4), 1200.0) * envelope(t, 0.001, 0.03)
    body = lowpass(noise(0.35, 5), 900.0) * envelope(t, 0.002, 0.09)
    zap = sweep(t, 900.0, 120.0, "saw") * envelope(t, 0.001, 0.05) * 0.4
    save("shoot.wav", crack * 0.8 + body + zap, 0.85)


def reload() -> None:
    t = t_axis(0.6)
    x = np.zeros_like(t)
    for at, seed, pitch in ((0.0, 6, 3000.0), (0.32, 7, 2200.0), (0.45, 8, 3500.0)):
        n = int(at * RATE)
        click_t = t[: len(t) - n]
        click = highpass(noise(len(click_t) / RATE, seed), pitch) * envelope(click_t, 0.001, 0.012)
        x[n:] += click
    save("reload.wav", x, 0.6)


def hit() -> None:
    t = t_axis(0.18)
    ping = sweep(t, 1800.0, 900.0) * envelope(t, 0.001, 0.05)
    knock = lowpass(noise(0.18, 9), 1500.0) * envelope(t, 0.001, 0.02)
    save("hit.wav", ping * 0.6 + knock, 0.7)


def break_() -> None:
    t = t_axis(0.7)
    crash = lowpass(noise(0.7, 10), 2500.0) * envelope(t, 0.002, 0.18)
    thud = sweep(t, 140.0, 50.0) * envelope(t, 0.003, 0.2)
    save("break.wav", crash * 0.7 + thud, 0.8)


def pickup() -> None:
    t = t_axis(0.35)
    a = np.sin(2 * np.pi * 880.0 * t) * envelope(t, 0.004, 0.08)
    late = np.clip(t - 0.07, 0.0, None)
    b = np.sin(2 * np.pi * 1320.0 * t) * envelope(late, 0.004, 0.12) * (t > 0.07)
    save("pickup.wav", a + b, 0.6)


def swing() -> None:
    t = t_axis(0.3)
    whoosh = lowpass(noise(0.3, 11), 700.0 + 2500.0 * np.sin(np.pi * t / 0.3))
    save("swing.wav", whoosh * np.sin(np.pi * t / 0.3) ** 2, 0.6)


def hurt() -> None:
    t = t_axis(0.3)
    grunt = sweep(t, 180.0, 110.0, "saw")
    grunt = lowpass(grunt, 900.0) * envelope(t, 0.01, 0.1)
    save("hurt.wav", grunt, 0.7)


def enemy_die() -> None:
    t = t_axis(0.6)
    wail = sweep(t, 420.0, 70.0, "square")
    wail = lowpass(wail, 1200.0) * envelope(t, 0.005, 0.2)
    hiss = highpass(noise(0.6, 12), 3000.0) * envelope(t, 0.005, 0.15) * 0.3
    save("enemy_die.wav", wail + hiss, 0.7)


def horn() -> None:
    t = t_axis(1.4)
    tone = sum(np.sin(2 * np.pi * f * t) / (i + 1) for i, f in enumerate((220.0, 440.0, 660.0, 880.0)))
    env = np.clip(t / 0.08, 0.0, 1.0) * np.clip((1.4 - t) / 0.4, 0.0, 1.0)
    save("horn.wav", lowpass(tone, 2000.0) * env, 0.7)


def click() -> None:
    t = t_axis(0.06)
    save("click.wav", np.sin(2 * np.pi * 2400.0 * t) * envelope(t, 0.001, 0.01), 0.5)


def fire_loop() -> None:
    seconds = 4.0
    t = t_axis(seconds + 0.5)
    roar = lowpass(noise(seconds + 0.5, 13), 400.0) * (0.6 + 0.4 * lowpass(noise(seconds + 0.5, 14), 3.0) * 20.0)
    pops = np.zeros_like(t)
    r = rng(15)
    for at in np.sort(r.uniform(0.0, seconds + 0.4, size=40)):
        n = int(at * RATE)
        m = min(len(t) - n, int(0.03 * RATE))
        pops[n:n + m] += r.uniform(0.4, 1.0) * highpass(noise(m / RATE, int(at * 1000)), 2000.0) * np.exp(-np.arange(m) / (0.004 * RATE))
    save("fire_loop.wav", loop(roar * 0.5 + pops, 0.5), 0.6)


def wind_loop() -> None:
    seconds = 6.0
    t = t_axis(seconds + 1.0)
    gust = 0.5 + 0.5 * np.sin(2 * np.pi * t / 3.5) * np.sin(2 * np.pi * t / 1.9)
    air = lowpass(noise(seconds + 1.0, 16), 300.0) * (0.4 + 0.6 * gust)
    save("wind_loop.wav", loop(air, 1.0), 0.5)


ALL = {
    "jump": jump,
    "step": step,
    "shoot": shoot,
    "reload": reload,
    "hit": hit,
    "break": break_,
    "pickup": pickup,
    "swing": swing,
    "hurt": hurt,
    "enemy_die": enemy_die,
    "horn": horn,
    "click": click,
    "fire_loop": fire_loop,
    "wind_loop": wind_loop,
}


if __name__ == "__main__":
    for name in sys.argv[1:] or list(ALL):
        ALL[name]()
