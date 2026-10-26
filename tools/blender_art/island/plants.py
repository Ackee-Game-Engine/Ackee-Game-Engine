"""The island's plants: the coconut palm the tiles paint, the sea-grape bush the scatter grows,
and the grass tufts the density map grows, each with its own coarser levels built here by hand.

A foliage layer draws a glTF file's first primitive with that file's own material, so each plant
is one mesh with one material: the palm's trunk and fronds share an atlas (`textures.py`
`palm_atlas`: bark on the left quarter, a frond cut out by its alpha on the rest), the bush is
cards of leaves, and a tuft is blades. The levels are made here rather than by the import's
simplifier because a simplifier cannot thin a crown of fronds sensibly: it collapses the cards it
should drop. Beyond the last level the foliage layer's impostor takes over (Phase 51g).

Coordinates are the engine's (+Y up); every plant stands on the origin.
"""

from __future__ import annotations

import math

import lib

# The palm atlas: bark is u in [0, 0.25], the frond u in [0.25, 1] with its midrib at 0.625,
# its base at v = 0.97 and its tip at v = 0.03 (glTF's v, down the image).
BARK_U = 0.25
FROND_MID = 0.625
FROND_HALF = 0.375

PALM_HEIGHT = 5.4


def _trunk_axis(t: float, lean: float) -> lib.Vec:
    """The trunk's centre at fraction `t` of its height: it leans as it rises, the way a palm
    grows out from the wind."""
    return (lean * t * t, PALM_HEIGHT * t, 0.25 * lean * t * t * t)


def palm(level: int) -> lib.Builder:
    """A coconut palm 5.4 m to its crown (the height of its collider in palm.foliage.ron)."""
    b = lib.Builder(("palm", "palm_mid", "palm_far")[level])
    sides, rings, fronds, segs, across = [(10, 14, 14, 10, 2), (6, 6, 10, 5, 1), (4, 3, 7, 2, 1)][level]
    lean = 0.55
    # Trunk: rings of `sides`, swelling at the foot and narrowing to the crown, bark V up the
    # height (repeating every 1.35 m) and U round it.
    ring_ids = []
    for i in range(rings + 1):
        t = i / rings
        c = _trunk_axis(t, lean)
        r = 0.2 - 0.06 * t + 0.12 * max(0.0, 0.18 - t) / 0.18
        ring = [b.vert((c[0] + r * math.cos(math.tau * k / sides), c[1],
                        c[2] + r * math.sin(math.tau * k / sides))) for k in range(sides + 1)]
        ring_ids.append((ring, t))
    for i in range(rings):
        lo, t0 = ring_ids[i]
        hi, t1 = ring_ids[i + 1]
        v0 = -t0 * PALM_HEIGHT / 1.35
        v1 = -t1 * PALM_HEIGHT / 1.35
        for k in range(sides):
            u0 = BARK_U * k / sides
            u1 = BARK_U * (k + 1) / sides
            # Walking k goes anticlockwise seen from above (+X towards +Z) - outward faces need
            # the ring order reversed.
            b.face([lo[k + 1], lo[k], hi[k], hi[k + 1]], [(u1, v0), (u0, v0), (u0, v1), (u1, v1)])
    top = _trunk_axis(1.0, lean)
    # The crown: fronds round the top, the lower ones drooping further, spread by the golden
    # angle so no two line up.
    for f in range(fronds):
        yaw = f * 2.39996 + 0.3
        upper = (f % 3) / 2.0  # 0, 0.5, 1: three tiers
        length = 3.3 + 0.5 * lib.hash01(71, f) - 0.4 * upper
        rise = 0.7 + 0.9 * upper
        droop = 0.7 + 1.0 * (1.0 - upper) + 0.4 * lib.hash01(73, f)
        width = 1.35
        d = (math.cos(yaw), 0.0, math.sin(yaw))
        side = (-d[2], 0.0, d[0])
        twist = 0.25 * (lib.hash01(79, f) - 0.5)
        cols = [-1.0, 0.0, 1.0] if across == 2 else [-1.0, 1.0]
        grid = []
        for s in range(segs + 1):
            t = s / segs
            reach = length * t
            y = top[1] - 0.05 + rise * math.sin(math.pi * 0.9 * t) * 1.3 - droop * t * t * t
            centre = (top[0] + d[0] * (0.08 + reach), y, top[2] + d[2] * (0.08 + reach))
            row = []
            for s_across in cols:
                half = width * 0.5 * s_across
                # The leaflets hang either side of the midrib in a V.
                sag = -0.22 * abs(s_across) * (0.3 + 0.7 * math.sin(math.pi * min(t * 1.2, 1.0)))
                tw = twist * s_across
                p = (centre[0] + side[0] * half, centre[1] + sag + tw * width * 0.5,
                     centre[2] + side[2] * half)
                u = FROND_MID + FROND_HALF * s_across
                v = 0.97 - 0.94 * t
                row.append((b.vert(p), (u, v)))
            grid.append(row)
        for s in range(segs):
            for c in range(len(cols) - 1):
                a0, a1 = grid[s][c], grid[s][c + 1]
                b0, b1 = grid[s + 1][c], grid[s + 1][c + 1]
                b.face([a0[0], a1[0], b1[0], b0[0]], [a0[1], a1[1], b1[1], b0[1]])
    return b


def bush(level: int) -> lib.Builder:
    """A sea-grape bush about 1.8 m across and 1.2 m high: cards of leaves round a low dome,
    each bent a little so the bush has no flat silhouette from any side."""
    b = lib.Builder(("bush", "bush_far")[level])
    cards, grid = [(26, 2), (11, 1)][level]
    for c in range(cards):
        yaw = c * 2.39996
        height_t = (c % 5) / 4.0
        elevation = math.radians(10 + 55 * height_t)
        radius = 0.55 * (1.0 - 0.45 * height_t)
        centre = (radius * math.cos(yaw) * 1.15, 0.25 + 0.8 * height_t,
                  radius * math.sin(yaw) * 1.15)
        normal = (math.cos(yaw) * math.cos(elevation), math.sin(elevation),
                  math.sin(yaw) * math.cos(elevation))
        tangent = lib.norm(lib.cross((0.0, 1.0, 0.0), normal))
        if lib.dot(tangent, tangent) < 1e-6:
            tangent = (1.0, 0.0, 0.0)
        bitangent = lib.norm(lib.cross(normal, tangent))
        size = 0.75 + 0.25 * lib.hash01(83, c)
        ids = []
        for j in range(grid + 1):
            row = []
            for i in range(grid + 1):
                su = i / grid - 0.5
                sv = j / grid - 0.5
                bend = -0.18 * (su * su + sv * sv) * size
                p = lib.add(lib.add(lib.add(centre, lib.mul(tangent, su * size)),
                                    lib.mul(bitangent, sv * size)), lib.mul(normal, bend))
                row.append((b.vert(p), (i / grid, 1.0 - j / grid)))
            ids.append(row)
        for j in range(grid):
            for i in range(grid):
                a0, a1 = ids[j][i], ids[j][i + 1]
                b0, b1 = ids[j + 1][i], ids[j + 1][i + 1]
                b.face([a0[0], a1[0], b1[0], b0[0]], [a0[1], a1[1], b1[1], b0[1]])
    return b


def tuft(level: int) -> lib.Builder:
    """A tuft of coastal grass, a third to half a metre tall (the size of the tufts the island
    grew before): blades curving out from the root, wide at the foot and pointed."""
    b = lib.Builder(("grass_tuft", "grass_tuft_far")[level])
    blades = [(0.0, 0.44), (0.9, 0.36), (1.8, 0.4), (2.7, 0.3), (3.6, 0.42), (4.5, 0.33),
              (5.4, 0.38)]
    segs = 3
    if level == 1:
        blades = [(0.0, 0.4), (2.1, 0.34), (4.2, 0.37)]
        segs = 1
    for k, (angle, height) in enumerate(blades):
        d = (math.cos(angle), 0.0, math.sin(angle))
        side = (-d[2], 0.0, d[0])
        width = 0.05 + 0.015 * lib.hash01(89, k)
        lean = 0.12 + 0.1 * lib.hash01(97, k)
        pts = []
        for s in range(segs + 1):
            t = s / segs
            centre = (d[0] * lean * t * t * height * 2.0, height * t, d[2] * lean * t * t * height * 2.0)
            half = width * 0.5 * (1.0 - t)
            pts.append((lib.add(centre, lib.mul(side, -half)), lib.add(centre, lib.mul(side, half)), t))
        for s in range(segs):
            l0, r0, t0 = pts[s]
            l1, r1, t1 = pts[s + 1]
            if s == segs - 1:
                tip = lib.lerp(l1, r1, 0.5)
                b.face([b.vert(l0), b.vert(r0), b.vert(tip)],
                       [(0.0, 1.0 - t0), (1.0, 1.0 - t0), (0.5, 0.0)])
            else:
                b.face([b.vert(l0), b.vert(r0), b.vert(r1), b.vert(l1)],
                       [(0.0, 1.0 - t0), (1.0, 1.0 - t0), (1.0, 1.0 - t1), (0.0, 1.0 - t1)])
    return b
