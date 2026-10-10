#!/usr/bin/env python3
"""Synthesizes the ragdoll playground's impact sounds (Phase 40f) and the net arena's gunfire and
ambience (Phase 40), so the samples ship no recorded audio.

    python scripts/make_impact_sounds.py

Seeded noise through envelopes, so a rerun writes the same bytes. The files are FLAC rather
than WAV: `samples/**/*.wav` goes to Git LFS, and these few kilobytes have no need of it. The
FLAC is written uncompressed (verbatim subframes), which every decoder reads and which needs
nothing beyond the standard library to write.
"""

import math
import random
import struct
from pathlib import Path

RATE = 22050
SAMPLES = Path(__file__).resolve().parent.parent / "samples"
OUT = SAMPLES / "ragdoll_playground_assets" / "sounds"
ARENA = SAMPLES / "net_arena_assets" / "sounds"


def crc8(data):
    crc = 0
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def crc16(data):
    crc = 0
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x8005) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def utf8_number(n):
    """FLAC's UTF-8-like coding of a frame number."""
    if n < 0x80:
        return bytes([n])
    if n < 0x800:
        return bytes([0xC0 | (n >> 6), 0x80 | (n & 0x3F)])
    return bytes([0xE0 | (n >> 12), 0x80 | ((n >> 6) & 0x3F), 0x80 | (n & 0x3F)])


def write_flac(path, samples, block=1024):
    """Mono 16-bit FLAC of `samples` (ints), every subframe verbatim."""
    total = len(samples)
    md5 = bytes(16)  # "not computed", which FLAC allows
    info = struct.pack(">HH", block, block)
    info += (0).to_bytes(3, "big") + (0).to_bytes(3, "big")  # frame sizes unknown
    # 20 bits rate, 3 bits channels-1, 5 bits bits-per-sample-1, 36 bits total samples.
    packed = (RATE << 44) | (0 << 41) | (15 << 36) | total
    info += packed.to_bytes(8, "big") + md5
    out = bytearray(b"fLaC")
    out += bytes([0x80]) + len(info).to_bytes(3, "big") + info  # last block: STREAMINFO
    for number, start in enumerate(range(0, total, block)):
        chunk = samples[start:start + block]
        header = bytearray([0xFF, 0xF8])
        # Block size 0111 (16-bit size at the end), rate 0000 (from STREAMINFO).
        header.append(0x70)
        # Mono, 16 bits a sample.
        header.append(0x08)
        header += utf8_number(number)
        header += struct.pack(">H", len(chunk) - 1)
        header.append(crc8(header))
        frame = bytearray(header)
        frame.append(0x02)  # verbatim subframe, no wasted bits
        for sample in chunk:
            frame += struct.pack(">h", sample)
        frame += struct.pack(">H", crc16(frame))
        out += frame
    path.write_bytes(bytes(out))


def render(seconds, seed, cutoff, body, decay):
    """A knock: low-passed noise plus a short low tone, under an exponential decay."""
    rng = random.Random(seed)
    alpha = 1.0 - math.exp(-2.0 * math.pi * cutoff / RATE)
    state = 0.0
    count = int(RATE * seconds)
    out = []
    for i in range(count):
        t = i / RATE
        state += alpha * (rng.uniform(-1.0, 1.0) - state)
        tone = math.sin(2.0 * math.pi * body * t) * 0.6
        out.append((state * 2.5 + tone) * math.exp(-t * decay))
    peak = max(1e-6, max(abs(s) for s in out))
    return [int(max(-1.0, min(1.0, s / peak * 0.9)) * 32767) for s in out]


def hum(seconds):
    """The arena's ambience bed: a low electrical hum with a slow swell, every part of it a whole
    number of cycles long so that it loops without a seam."""
    count = int(RATE * seconds)
    out = []
    for i in range(count):
        t = i / RATE
        swell = 0.75 + 0.25 * math.sin(2.0 * math.pi * t / seconds)
        tone = (
            math.sin(2.0 * math.pi * 55.0 * t) * 0.5
            + math.sin(2.0 * math.pi * 110.0 * t) * 0.3
            + math.sin(2.0 * math.pi * 165.0 * t) * 0.12
            + math.sin(2.0 * math.pi * 330.0 * t) * 0.05
        )
        out.append(tone * swell)
    peak = max(abs(s) for s in out)
    return [int(s / peak * 0.5 * 32767) for s in out]


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for index, (cutoff, body) in enumerate([(1800, 95), (2400, 120), (1500, 80)], start=1):
        write_flac(OUT / f"thud{index}.flac", render(0.22, index, cutoff, body, 26.0))
    write_flac(OUT / "clack.flac", render(0.12, 9, 5200, 340, 48.0))
    ARENA.mkdir(parents=True, exist_ok=True)
    for index, (cutoff, body) in enumerate([(7000, 160), (6200, 140), (7600, 180)], start=1):
        write_flac(ARENA / f"shot{index}.flac", render(0.3, 20 + index, cutoff, body, 18.0))
    write_flac(ARENA / "arena_hum.flac", hum(4.0))


if __name__ == "__main__":
    main()
