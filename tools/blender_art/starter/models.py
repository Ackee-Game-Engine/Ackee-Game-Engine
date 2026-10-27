"""The starter pack's props (Phase 91d): a crate, a barrel, a boulder, a pillar, a pine (trunk and
crown), a range target, a gem, a campfire's logs and stones, and a modular wall.

One builder per material, as the villa and the night market do: a scene's material dresses a
model's first slot, so each model is one material and its maps are named by the pack's material
files (`samples/starter_assets/materials`). Coordinates are the engine's, metres, +Y up; each
model's origin is where its prefab expects it (the crate's centre, the pillar's foot), noted on
each. Everything here is CC0 (`samples/starter_assets/LICENSES.md`).
"""

from __future__ import annotations

import math

import lib


def crate() -> lib.Builder:
    """A metre cube of planks with a frame round each face; its origin is its centre."""
    b = lib.Builder("crate")
    h = 0.5
    lib.box(b, (-h + 0.04, -h + 0.04, -h + 0.04), (h - 0.04, h - 0.04, h - 0.04), 1.0)
    # The frame: twelve battens along the edges, standing proud of the planks.
    t = 0.07
    for sx in (-1, 1):
        for sy in (-1, 1):
            # Along Z.
            lib.box(b, (sx * h - (t if sx > 0 else 0.0), sy * h - (t if sy > 0 else 0.0), -h),
                    (sx * h + (0.0 if sx > 0 else t), sy * h + (0.0 if sy > 0 else t), h), 1.0)
            # Along X.
            lib.box(b, (-h, sy * h - (t if sy > 0 else 0.0), sx * h - (t if sx > 0 else 0.0)),
                    (h, sy * h + (0.0 if sy > 0 else t), sx * h + (0.0 if sx > 0 else t)), 1.0)
            # Up the corners.
            lib.box(b, (sx * h - (t if sx > 0 else 0.0), -h, sy * h - (t if sy > 0 else 0.0)),
                    (sx * h + (0.0 if sx > 0 else t), h, sy * h + (0.0 if sy > 0 else t)), 1.0)
    return b


def barrel() -> lib.Builder:
    """A steel drum 1.2 m tall and 0.8 across, with two rolled hoops; its origin is its centre."""
    b = lib.Builder("barrel")
    r = 0.4
    profile = [(0.0, -0.6), (r - 0.02, -0.6), (r, -0.58), (r, -0.25), (r + 0.02, -0.23), (r + 0.02, -0.19),
               (r, -0.17), (r, 0.17), (r + 0.02, 0.19), (r + 0.02, 0.23), (r, 0.25), (r, 0.58),
               (r - 0.02, 0.6), (0.0, 0.6)]
    lib.lathe(b, profile, 24, sharp={1, 11, 12}, tile=1.0)
    return b


def rock() -> lib.Builder:
    """A boulder about two metres across: a squashed sphere pushed in and out by fixed noise;
    its origin is at its foot, with a little of it below the ground."""
    b = lib.Builder("rock")
    rings, segments = 9, 14
    verts = {}
    for i in range(rings + 1):
        lat = math.pi * i / rings - math.pi / 2
        for j in range(segments):
            lon = math.tau * j / segments
            n = 0.82 + 0.3 * lib.hash01(i * 31 + 7, j * 17 + 3)
            x = math.cos(lat) * math.cos(lon) * 1.0 * n
            z = math.cos(lat) * math.sin(lon) * 0.85 * n
            y = math.sin(lat) * 0.7 * n + 0.55
            verts[(i, j)] = (x, max(y, -0.1), z)
    for i in range(rings):
        for j in range(segments):
            j1 = (j + 1) % segments
            pts = [verts[(i, j)], verts[(i + 1, j)], verts[(i + 1, j1)], verts[(i, j1)]]
            lib.poly(b, pts, 1.5)
    return b


def pillar() -> lib.Builder:
    """A square stone pillar four metres tall: a plinth, the shaft and a capital; its origin is
    at its foot."""
    b = lib.Builder("pillar")
    lib.box(b, (-0.55, 0.0, -0.55), (0.55, 0.3, 0.55), 1.0)
    lib.box(b, (-0.45, 0.3, -0.45), (0.45, 3.6, 0.45), 1.0)
    lib.box(b, (-0.55, 3.6, -0.55), (0.55, 4.0, 0.55), 1.0)
    return b


def pine_trunk() -> lib.Builder:
    """A pine's trunk, tapering from 0.35 m across at the ground to a point; origin at its foot."""
    b = lib.Builder("pine_trunk")
    lib.lathe(b, [(0.0, -0.2), (0.3, -0.2), (0.24, 1.2), (0.16, 3.0), (0.06, 5.2), (0.0, 5.6)], 10, tile=1.0)
    return b


def pine_crown() -> lib.Builder:
    """A pine's crown: three cones of needles, one over another; origin at the trunk's foot."""
    b = lib.Builder("pine_crown")
    for base, top, radius in ((1.4, 3.6, 1.6), (2.6, 4.6, 1.25), (3.7, 5.8, 0.85)):
        lib.lathe(b, [(0.0, base + 0.25), (radius, base), (0.0, top)], 12, sharp={1}, tile=1.5)
    return b


def target() -> lib.Builder:
    """A range target: a round board on a post, two metres tall; its origin is the centre of
    its collider (a metre up). The board's face is the whole of the target texture."""
    b = lib.Builder("target")
    # The board: a disc 0.9 across, 6 cm thick, centred at 0.35 above the origin.
    cy, r, d = 0.35, 0.45, 0.03
    segments = 24
    front, back = [], []
    for k in range(segments):
        a = math.tau * k / segments
        front.append((r * math.cos(a), cy + r * math.sin(a), d))
        back.append((r * math.cos(a), cy + r * math.sin(a), -d))
    uv = [(0.5 + 0.5 * math.cos(math.tau * k / segments), 0.5 - 0.5 * math.sin(math.tau * k / segments))
          for k in range(segments)]
    b.face([b.vert(p) for p in front], uv)
    b.face([b.vert(p) for p in reversed(back)], list(reversed(uv)))
    for k in range(segments):
        k1 = (k + 1) % segments
        lib.poly(b, [back[k], back[k1], front[k1], front[k]], 0.1)
    # The post and its foot.
    lib.box(b, (-0.05, -1.0, -0.05), (0.05, cy - r + 0.05, 0.05), 0.5)
    lib.box(b, (-0.3, -1.0, -0.2), (0.3, -0.92, 0.2), 0.5)
    return b


def gem() -> lib.Builder:
    """A six-sided crystal, 0.7 tall, glowing in the gem material; origin at its middle."""
    b = lib.Builder("gem")
    lib.lathe(b, [(0.0, -0.35), (0.22, -0.05), (0.18, 0.15), (0.0, 0.35)], 6, sharp={1, 2}, tile=1.0)
    return b


def campfire_logs() -> lib.Builder:
    """Four logs leaned together over the embers; origin at the fire's centre on the ground."""
    b = lib.Builder("campfire_logs")
    for k in range(4):
        a = math.tau * k / 4 + 0.4
        foot = (0.65 * math.cos(a), 0.05, 0.65 * math.sin(a))
        head = (0.08 * math.cos(a), 0.55, 0.08 * math.sin(a))
        lib.tube(b, [foot, head], 0.08, 8, tile=1.0)
    return b


def campfire_stones() -> lib.Builder:
    """A ring of ten stones round the fire; origin at the fire's centre on the ground."""
    b = lib.Builder("campfire_stones")
    for k in range(10):
        a = math.tau * k / 10
        cx, cz = 0.95 * math.cos(a), 0.95 * math.sin(a)
        s = 0.12 + 0.05 * lib.hash01(k, 5)
        lib.oriented_box(b, (cx, s * 0.8, cz), (s * 1.3, s, s), math.degrees(a) + 20.0 * lib.hash01(k, 9), 0.5)
    return b


def wall() -> lib.Builder:
    """A modular wall four metres long, three tall and half a metre thick, for blocking out a
    level; its origin is at the middle of its foot."""
    b = lib.Builder("wall")
    lib.box(b, (-2.0, 0.0, -0.25), (2.0, 3.0, 0.25), 2.0)
    # A coping along the top.
    lib.box(b, (-2.0, 3.0, -0.3), (2.0, 3.12, 0.3), 2.0)
    return b
