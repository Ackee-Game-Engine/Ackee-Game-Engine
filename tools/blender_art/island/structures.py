"""What people left on the island: a timber jetty off the beach, driftwood, and on the rock cap a
whitewashed lighthouse with the ruin of its keeper's cottage.

One builder per material, as the villa does (a scene's material dresses a model's first slot
only, so a model is one material): the lighthouse is its tower (whitewash), its ironwork and its
glazing; the ruin is masonry. Coordinates are the engine's, metres, +Y up; the jetty's shore end
is at the origin and it runs out along +Z with its deck at y = 0; the lighthouse and the ruin
stand on the origin.
"""

from __future__ import annotations

import math

import lib


def _post(b: lib.Builder, x: float, z: float, y0: float, y1: float, r: float, sides: int,
          tile: float = 1.0, lean: float = 0.0) -> None:
    """A round timber pile or post, its grain (the texture's V) running up it."""
    ring_lo, ring_hi = [], []
    for k in range(sides + 1):
        a = math.tau * k / sides
        ring_lo.append(b.vert((x + r * math.cos(a), y0, z + r * math.sin(a))))
        ring_hi.append(b.vert((x + r * math.cos(a) + lean, y1, z + r * math.sin(a))))
    circ = math.tau * r
    for k in range(sides):
        u0, u1 = circ * k / sides / tile, circ * (k + 1) / sides / tile
        b.face([ring_lo[k + 1], ring_lo[k], ring_hi[k], ring_hi[k + 1]],
               [(u1, -y0 / tile), (u0, -y0 / tile), (u0, -y1 / tile), (u1, -y1 / tile)])
    top = b.vert((x + lean, y1, z))
    for k in range(sides):
        b.face([top, ring_hi[k + 1], ring_hi[k]], [(0.5, 0.5)] * 3)


def _grain_box(b: lib.Builder, lo: lib.Vec, hi: lib.Vec, along: str, tile: float = 1.0) -> None:
    """A box whose grain (V) runs along `along` ("x" or "z") on every face that has that axis."""
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    faces = {
        "x": [(x0, y0, z0), (x0, y0, z1), (x0, y1, z1), (x0, y1, z0)],
        "X": [(x1, y0, z1), (x1, y0, z0), (x1, y1, z0), (x1, y1, z1)],
        "y": [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)],
        "Y": [(x0, y1, z1), (x1, y1, z1), (x1, y1, z0), (x0, y1, z0)],
        "z": [(x1, y0, z0), (x0, y0, z0), (x0, y1, z0), (x1, y1, z0)],
        "Z": [(x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)],
    }
    for key, pts in faces.items():
        def uv(p: lib.Vec) -> tuple[float, float]:
            if along == "z":
                cross_axis = p[0] if key in "yYzZ" else p[1]
                if key in "zZ":
                    return (p[0] / tile, -p[1] / tile)
                return (cross_axis / tile, -p[2] / tile)
            cross_axis = p[2] if key in "yYxX" else p[1]
            if key in "xX":
                return (p[2] / tile, -p[1] / tile)
            return (cross_axis / tile, -p[0] / tile)
        lib.poly(b, pts, tile, [uv(p) for p in pts])


# ----- the jetty --------------------------------------------------------------------------------

JETTY_LENGTH = 42.0
JETTY_WIDTH = 2.4


def jetty() -> lib.Builder:
    """Planks across three stringers on pairs of piles every three metres, cross-braced, with
    bollards and a ladder at the seaward end. The piles run nine metres down, into the sand."""
    b = lib.Builder("jetty")
    hw = JETTY_WIDTH * 0.5
    plank = 0.2
    gap = 0.018
    z = 0.0
    k = 0
    while z + plank <= JETTY_LENGTH:
        # A few planks are missing or short, as on any old jetty; never two in a row.
        jitter = 0.04 * (lib.hash01(301, k) - 0.5)
        short = lib.hash01(303, k) > 0.93
        x0 = -hw - 0.05 + jitter
        x1 = hw + 0.05 + jitter - (0.5 if short else 0.0)
        drop = 0.012 * lib.hash01(307, k)
        _grain_box(b, (x0, -0.05 - drop, z), (x1, -drop, z + plank), "x")
        z += plank + gap
        k += 1
    # Stringers under the planks.
    for x in (-hw + 0.15, 0.0, hw - 0.15):
        _grain_box(b, (x - 0.08, -0.33, -0.2), (x + 0.08, -0.05, JETTY_LENGTH + 0.2), "z", 2.0)
    # Piles in pairs, a cap beam across each pair, and diagonal bracing between them.
    pz = 0.6
    i = 0
    while pz < JETTY_LENGTH:
        for x in (-hw - 0.05, hw + 0.05):
            _post(b, x, pz, -9.0, 0.25 if i % 4 == 0 else -0.05, 0.13, 8, 1.0)
        _grain_box(b, (-hw - 0.25, -0.5, pz - 0.1), (hw + 0.25, -0.33, pz + 0.1), "x")
        if i % 2 == 1:
            lib.beam(b, (-hw - 0.05, -2.6, pz), (hw + 0.05, -0.55, pz), 0.08, 0.16, (0.0, 0.0, 1.0))
        pz += 3.0
        i += 1
    # Bollards at the end, and a ladder down the seaward end.
    for x in (-hw + 0.25, hw - 0.25):
        _post(b, x, JETTY_LENGTH - 0.4, -0.05, 0.6, 0.12, 10, 1.0)
    for x in (-0.3, 0.3):
        _grain_box(b, (x - 0.04, -3.0, JETTY_LENGTH + 0.12), (x + 0.04, 0.5, JETTY_LENGTH + 0.2), "z")
    for r in range(8):
        y = -2.7 + r * 0.38
        _grain_box(b, (-0.3, y, JETTY_LENGTH + 0.13), (0.3, y + 0.05, JETTY_LENGTH + 0.19), "x")
    return b


# ----- driftwood --------------------------------------------------------------------------------


def _log(b: lib.Builder, path: list[lib.Vec], radii: list[float], sides: int) -> None:
    """A tapering log along a polyline, grain along it, the cut ends capped."""
    n = len(path)
    rings = []
    prev_side = None
    run = [0.0]
    for i in range(1, n):
        run.append(run[-1] + math.sqrt(lib.dot(lib.sub(path[i], path[i - 1]),
                                               lib.sub(path[i], path[i - 1]))))
    for i in range(n):
        t = lib.norm(lib.sub(path[min(i + 1, n - 1)], path[max(i - 1, 0)]))
        if prev_side is None:
            side = lib.norm(lib.cross(t, (0.0, 1.0, 0.0)))
        else:
            side = lib.norm(lib.sub(prev_side, lib.mul(t, lib.dot(prev_side, t))))
        prev_side = side
        up = lib.cross(side, t)
        ring = []
        for k in range(sides + 1):
            a = math.tau * k / sides
            # Bark long gone: the wood is fluted where it split along its rays.
            r = radii[i] * (1.0 + 0.07 * math.sin(a * 5 + i))
            ring.append(b.vert(lib.add(path[i], lib.add(lib.mul(side, math.cos(a) * r),
                                                        lib.mul(up, math.sin(a) * r)))))
        rings.append(ring)
    for i in range(n - 1):
        for k in range(sides):
            u0, u1 = k / sides * 0.6, (k + 1) / sides * 0.6
            b.face([rings[i][k], rings[i][k + 1], rings[i + 1][k + 1], rings[i + 1][k]],
                   [(u0, -run[i]), (u1, -run[i]), (u1, -run[i + 1]), (u0, -run[i + 1])])
    for end, ring in ((0, rings[0]), (1, rings[-1])):
        centre = b.vert(path[0] if end == 0 else path[-1])
        for k in range(sides):
            idx = [centre, ring[k + 1], ring[k]] if end == 0 else [centre, ring[k], ring[k + 1]]
            b.face(idx, [(0.5, 0.5), (0.5 + 0.1 * math.cos(k), 0.5), (0.5, 0.6)])


def driftwood(variant: int) -> lib.Builder:
    b = lib.Builder(f"driftwood_{variant}")
    if variant == 0:
        # A trunk four metres long, bleached, with its root flare and two snapped limbs.
        path = [(-2.0 + 4.0 * t, 0.28 + 0.06 * math.sin(t * 3.0), 0.25 * math.sin(t * 2.2))
                for t in [i / 9 for i in range(10)]]
        radii = [0.34, 0.27, 0.24, 0.22, 0.21, 0.2, 0.18, 0.16, 0.14, 0.12]
        _log(b, path, radii, 12)
        _log(b, [(-0.4, 0.4, 0.15), (-0.1, 0.75, 0.45), (0.05, 0.95, 0.6)], [0.09, 0.07, 0.05], 7)
        _log(b, [(0.9, 0.35, 0.0), (1.2, 0.45, -0.5), (1.3, 0.5, -0.85)], [0.08, 0.06, 0.04], 7)
    else:
        # A forked branch, half buried.
        path = [(-1.3 + 2.6 * t, 0.12 + 0.05 * math.sin(t * 5.0), 0.15 * math.sin(t * 4.0))
                for t in [i / 7 for i in range(8)]]
        _log(b, path, [0.15, 0.14, 0.13, 0.12, 0.11, 0.1, 0.08, 0.07], 9)
        _log(b, [(0.2, 0.15, 0.1), (0.8, 0.2, 0.6), (1.2, 0.18, 0.95)], [0.07, 0.06, 0.04], 7)
    return b


# ----- the lighthouse ---------------------------------------------------------------------------

TOWER_HEIGHT = 11.0


def lighthouse() -> dict[str, lib.Builder]:
    """A small harbour light of the nineteenth-century kind: a tapering round tower of rendered
    stone on a plinth, a corbelled gallery, an iron lantern with its railing, glazing and a domed
    cap with a ventilator ball. About fifteen metres to the ball."""
    tower = lib.Builder("lighthouse_tower")
    iron = lib.Builder("lighthouse_iron")
    glass = lib.Builder("lighthouse_glass")
    h = TOWER_HEIGHT
    profile = [(3.0, -1.5), (3.0, 0.6), (2.75, 0.75), (2.5, 0.85), (2.42, 1.2), (1.95, h),
               (2.05, h + 0.15), (2.3, h + 0.35), (2.55, h + 0.55), (2.6, h + 0.75), (0.0, h + 0.75)]
    lib.lathe(tower, profile, 28, sharp={1, 2, 3, 4, 5, 6, 7, 8, 9}, tile=2.0, uv_mode="height")
    # Slit windows up the tower and the door at its foot, recessed in dark painted iron.
    for i, (y, ang) in enumerate([(3.0, 30.0), (5.6, 150.0), (8.2, 270.0)]):
        r = 2.42 + (1.95 - 2.42) * (y - 1.2) / (h - 1.2)
        lib.oriented_box(iron, (r * math.sin(math.radians(ang)) * 0.985, y,
                                r * math.cos(math.radians(ang)) * 0.985),
                         (0.22, 0.45, 0.06), ang)
    lib.oriented_box(iron, (0.0, 1.95, 2.33), (0.5, 1.05, 0.08), 0.0)
    lib.box(tower, (-0.75, 0.85, 2.0), (0.75, 1.0, 2.75))  # the doorstep
    # The lantern: a sill, twelve mullions, the glazing between them and a domed cap.
    base = h + 0.75
    lib.lathe(iron, [(1.4, base), (1.4, base + 0.6), (1.32, base + 0.6)], 24, sharp={1},
              tile=1.0, uv_mode="height")
    lib.lathe(glass, [(1.28, base + 0.6), (1.28, base + 2.2)], 12, tile=1.0, uv_mode="height")
    for k in range(12):
        a = math.tau * (k + 0.5) / 12
        lib.oriented_box(iron, (1.3 * math.sin(a), base + 1.4, 1.3 * math.cos(a)),
                         (0.05, 0.8, 0.05), math.degrees(a))
    lib.lathe(iron, [(1.45, base + 2.2), (1.45, base + 2.35), (1.2, base + 2.6), (0.75, base + 3.05),
                     (0.18, base + 3.3), (0.0, base + 3.3)], 24, sharp={1}, tile=1.0)
    lib.lathe(iron, [(0.0, base + 3.25), (0.18, base + 3.35), (0.24, base + 3.55), (0.18, base + 3.75),
                     (0.0, base + 3.82)], 12, tile=1.0)
    # The gallery's railing: posts and two rails round the walk.
    for k in range(24):
        a = math.tau * k / 24
        lib.oriented_box(iron, (2.45 * math.sin(a), h + 1.25, 2.45 * math.cos(a)),
                         (0.025, 0.5, 0.025), math.degrees(a))
    for y in (h + 1.25, h + 1.72):
        lib.tube(iron, [(2.45 * math.sin(math.tau * k / 32), y, 2.45 * math.cos(math.tau * k / 32))
                        for k in range(32)], 0.025, 5, closed=True)
    return {"tower": tower, "iron": iron, "glass": glass}


def ruin() -> lib.Builder:
    """The keeper's cottage, roofless: rubble walls 0.6 m thick round a room seven metres by
    five, broken down to a metre in places and standing to three at the gable, a doorway and two
    windows, and stones fallen from the tops lying about. Its front faces +Z."""
    b = lib.Builder("ruin")
    w, d, t = 7.0, 5.0, 0.6
    step = 0.5

    def top(u: float, wall: int) -> float:
        # Standing highest at the west gable, lowest at the seaward corner.
        base = [2.2, 1.6, 2.6, 1.4][wall]
        dip = 1.1 * lib.hash01(503, wall, int(u / step)) ** 2
        return max(0.6, base - dip + (0.6 if wall == 2 and abs(u - 2.5) < 1.2 else 0.0))

    walls = [  # origin, along, length; walked anticlockwise seen from above, outside on the right
        ((-w / 2, 0.0, d / 2), (1.0, 0.0, 0.0), w),
        ((w / 2, 0.0, d / 2), (0.0, 0.0, -1.0), d),
        ((w / 2, 0.0, -d / 2), (-1.0, 0.0, 0.0), w),
        ((-w / 2, 0.0, -d / 2), (0.0, 0.0, 1.0), d),
    ]
    openings = {0: [(2.8, 3.8, 0.0, 2.1)], 1: [(1.8, 3.0, 0.9, 1.9)], 3: [(2.0, 3.0, 0.9, 1.9)]}
    for index, (origin, along, length) in enumerate(walls):
        outward = (-along[2], 0.0, along[0])
        n = int(round(length / step))
        for i in range(n):
            u0, u1 = i * step, (i + 1) * step
            um = 0.5 * (u0 + u1)
            hi = top(um, index)
            spans = [(0.0, hi)]
            for (o0, o1, y0, y1) in openings.get(index, []):
                if o0 <= um <= o1:
                    spans = [(0.0, y0)] if y0 > 0 else []
                    if hi > y1 + 0.3:
                        spans.append((y1, hi))
            for (y0, y1) in spans:
                if y1 - y0 < 0.05:
                    continue
                corners = []
                for u in (u0, u1):
                    pin = lib.add(origin, lib.mul(along, u))
                    pout = lib.add(pin, lib.mul(outward, t * 0.5))
                    pinn = lib.sub(pin, lib.mul(outward, t * 0.5))
                    corners.append((pout, pinn))
                (o_a, i_a), (o_b, i_b) = corners
                y_jag = 0.12 * (lib.hash01(509, index, i) - 0.5)
                ytop = y1 + y_jag
                lib.poly(b, [(o_a[0], y0, o_a[2]), (o_b[0], y0, o_b[2]), (o_b[0], ytop, o_b[2]),
                             (o_a[0], ytop, o_a[2])], 2.0)
                lib.poly(b, [(i_b[0], y0, i_b[2]), (i_a[0], y0, i_a[2]), (i_a[0], ytop, i_a[2]),
                             (i_b[0], ytop, i_b[2])], 2.0)
                lib.poly_facing(b, [(o_a[0], ytop, o_a[2]), (o_b[0], ytop, o_b[2]),
                                    (i_b[0], ytop, i_b[2]), (i_a[0], ytop, i_a[2])],
                                (0.0, 1.0, 0.0), 2.0)
                if y0 > 0.0:
                    lib.poly_facing(b, [(o_a[0], y0, o_a[2]), (o_b[0], y0, o_b[2]),
                                        (i_b[0], y0, i_b[2]), (i_a[0], y0, i_a[2])],
                                    (0.0, -1.0, 0.0), 2.0)
                # The ends of each column are the faces a neighbour's step leaves showing.
                for (o_p, i_p, sign) in ((o_a, i_a, -1.0), (o_b, i_b, 1.0)):
                    lib.poly_facing(b, [(o_p[0], y0, o_p[2]), (i_p[0], y0, i_p[2]),
                                        (i_p[0], ytop, i_p[2]), (o_p[0], ytop, o_p[2])],
                                    lib.mul(along, sign), 2.0)
    # Fallen stones.
    for k in range(14):
        a = lib.hash01(521, k) * math.tau
        r = 4.2 + 2.0 * lib.hash01(523, k)
        x, z = r * math.cos(a) * 1.1, r * math.sin(a) * 0.9
        s = 0.18 + 0.14 * lib.hash01(527, k)
        lib.oriented_box(b, (x, s * 0.6, z), (s * 1.4, s * 0.8, s), math.degrees(a) + 20.0, 2.0)
    return b
