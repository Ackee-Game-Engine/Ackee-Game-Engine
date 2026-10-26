"""The night market's models: the stalls (their timber frame, the striped awning, crates, produce
and a charcoal grill), the paper lanterns and the stall lamps, the signboards, the cobbled
street, and the cables and festoon bulbs the lantern strings hang from.

One builder per material, as the villa does: a scene's material dresses a model's first slot,
so each model is one material, and the stall's colourways and signs are material files over the
same meshes. Coordinates are the engine's, metres, +Y up. A stall's front faces +Z, and nothing
solid at a shopper's height leaves the footprint the crowd keeps out of (|x| <= 2.5,
-1.6 <= z <= 1.7); the awning's valance and the sign overhang it above head height.
"""

from __future__ import annotations

import math

import lib

# The lantern strings, as tools/generate_market.py lays them: 24 strings across the aisle, 2.5 m
# apart from z = -28.75, each of 20 lanterns from x = -4.75 to 4.75, sagging 0.6 m from 3.7 m.
STRINGS = 24
LANTERNS_PER_STRING = 20
# Where the cables run: over masts behind the stalls' counters (x = +-5.6 in the square), 4 m up.
CABLE_X = 5.6
MAST = (-2.3, 0.4)
CABLE_Y = 4.0
STALL_Z = [-27.0 + 6.0 * i for i in range(10)]


def lantern_y(t: float) -> float:
    return 3.7 - 0.6 * (1.0 - (2.0 * t - 1.0) ** 2)


# ----- the stall ----------------------------------------------------------------------------------


def _post(b: lib.Builder, x: float, z: float, y0: float, y1: float, half: float) -> None:
    """A square post with its grain up it."""
    lib.box(b, (x - half, y0, z - half), (x + half, y1, z + half), 1.0)


def stall_frame() -> lib.Builder:
    """Four posts, a back of boards with two shelves, a counter of boards on a frame, rafters
    for the awning and the mast the lantern cable runs over."""
    b = lib.Builder("stall_frame")
    # Posts: the back pair to the awning's high edge, the front pair to its low one.
    for x in (-2.4, 2.4):
        _post(b, x, -1.4, 0.0, 3.25, 0.07)
        _post(b, x, 1.55, 0.0, 2.8, 0.07)
        # A rafter along the side from back to front, under the canvas.
        lib.beam(b, (x, 3.12, -1.45), (x, 2.68, 1.62), 0.1, 0.12)
    # Back: boards across, from the ground to 2.6 m, and two shelves on brackets.
    lib.box(b, (-2.45, 0.0, -1.5), (2.45, 2.6, -1.42), 1.0)
    for y in (1.35, 1.85):
        lib.box(b, (-2.3, y, -1.42), (2.3, y + 0.04, -1.1), 1.0)
        for x in (-1.8, 0.0, 1.8):
            lib.box(b, (x - 0.03, y - 0.18, -1.42), (x + 0.03, y, -1.25), 1.0)
    # Top rails front and back.
    lib.box(b, (-2.47, 3.1, -1.47), (2.47, 3.22, -1.33), 1.0)
    lib.box(b, (-2.47, 2.66, 1.48), (2.47, 2.78, 1.62), 1.0)
    # The counter: a top on a boxed front, the boards running across.
    lib.box(b, (-2.25, 0.92, 0.55), (2.25, 1.0, 1.5), 1.0)
    lib.box(b, (-2.2, 0.0, 1.38), (2.2, 0.92, 1.46), 1.0)
    for x in (-2.15, 2.15):
        lib.box(b, (x - 0.05, 0.0, 0.6), (x + 0.05, 0.92, 1.4), 1.0)
    # The mast the lantern cable runs over, up through the canvas behind the counter's end.
    mx, mz = MAST
    _post(b, mx, mz, 0.0, CABLE_Y + 0.1, 0.06)
    lib.box(b, (mx - 0.06, CABLE_Y - 0.06, mz - 0.12), (mx + 0.06, CABLE_Y, mz + 0.12), 1.0)
    return b


def stall_awning() -> lib.Builder:
    """The canvas: stretched over the rafters from the back rail to the front one, sagging a
    little between them, with a scalloped valance hanging from the front edge. The stripes run
    down the slope."""
    b = lib.Builder("stall_awning")
    cols, rows = 12, 6
    x0, x1 = -2.55, 2.55
    zb, zf = -1.5, 1.7
    yb, yf = 3.26, 2.8
    grid = []
    for j in range(rows + 1):
        t = j / rows
        row = []
        for i in range(cols + 1):
            s = i / cols
            x = x0 + (x1 - x0) * s
            z = zb + (zf - zb) * t
            sag = 0.09 * math.sin(math.pi * s) * math.sin(math.pi * t)
            y = yb + (yf - yb) * t - sag + 0.02
            row.append((b.vert((x, y, z)), (s * 2.55, t * 1.7)))
        grid.append(row)
    for j in range(rows):
        for i in range(cols):
            a0, a1 = grid[j][i], grid[j][i + 1]
            c0, c1 = grid[j + 1][i], grid[j + 1][i + 1]
            # Top side, then the underside the shoppers see.
            b.face([a0[0], c0[0], c1[0], a1[0]], [a0[1], c0[1], c1[1], a1[1]])
    under = []
    for row in grid:
        under.append([(b.vert(lib.add(b.verts[v], (0.0, -0.012, 0.0))), uv) for (v, uv) in row])
    for j in range(rows):
        for i in range(cols):
            a0, a1 = under[j][i], under[j][i + 1]
            c0, c1 = under[j + 1][i], under[j + 1][i + 1]
            b.face([a0[0], a1[0], c1[0], c0[0]], [a0[1], a1[1], c1[1], c0[1]])
    # The valance: scallops along the front, both faces.
    flaps = 10
    for k in range(flaps):
        xa = x0 + (x1 - x0) * k / flaps
        xb = x0 + (x1 - x0) * (k + 1) / flaps
        xm = 0.5 * (xa + xb)
        top_y = yf - 0.01
        pts = [(xa, top_y, zf), (xb, top_y, zf), (xb, top_y - 0.22, zf), (xm, top_y - 0.34, zf),
               (xa, top_y - 0.22, zf)]
        uvs = [((p[0] - x0) / 2.0, 1.7 + (top_y - p[1])) for p in pts]
        lib.poly(b, pts, 1.0, uvs)
        back = [lib.add(p, (0.0, 0.0, -0.01)) for p in reversed(pts)]
        lib.poly(b, back, 1.0, list(reversed(uvs)))
    return b


def _crate(b: lib.Builder, centre: lib.Vec, size: lib.Vec, yaw: float) -> None:
    """A slatted crate: corner posts and three slats a side, a slatted bottom showing at the
    top through the open crate."""
    cx, cy, cz = centre
    hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
    parts = []
    for sx in (-1, 1):
        for sz in (-1, 1):
            parts.append(((sx * (hx - 0.025), 0.0, sz * (hz - 0.025)), (0.025, hy, 0.025)))
    for k in range(3):
        y = -hy + (k + 0.5) * size[1] / 3
        parts += [((0.0, y, hz - 0.01), (hx, size[1] / 8, 0.01)),
                  ((0.0, y, -hz + 0.01), (hx, size[1] / 8, 0.01)),
                  ((hx - 0.01, y, 0.0), (0.01, size[1] / 8, hz)),
                  ((-hx + 0.01, y, 0.0), (0.01, size[1] / 8, hz))]
    parts.append(((0.0, -hy + 0.04, 0.0), (hx - 0.02, 0.012, hz - 0.02)))
    for (p, half) in parts:
        lib.oriented_box(b, lib.add((cx, cy + hy, cz), lib.rot_y(p, yaw)), half, yaw, 0.6)


def crates() -> lib.Builder:
    """Crates stacked at the counter's ends and on the ground behind it."""
    b = lib.Builder("crates")
    _crate(b, (-1.95, 0.0, -0.6), (0.55, 0.38, 0.4), 4.0)
    _crate(b, (-1.95, 0.38, -0.62), (0.55, 0.38, 0.4), -3.0)
    _crate(b, (-1.35, 0.0, -0.7), (0.55, 0.38, 0.4), 9.0)
    _crate(b, (1.95, 0.0, -0.75), (0.5, 0.32, 0.38), -6.0)
    _crate(b, (1.95, 0.0, 0.1), (0.5, 0.32, 0.38), 2.0)
    # Two open crates on the counter, which the produce fills.
    _crate(b, (-1.2, 1.0, 1.0), (0.6, 0.18, 0.42), 2.0)
    _crate(b, (0.0, 1.0, 1.0), (0.6, 0.18, 0.42), -2.0)
    return b


def _fruit(b: lib.Builder, centre: lib.Vec, radius: float, kind: int, squash: float = 1.0) -> None:
    """A low-poly fruit mapped onto its cell of the produce atlas."""
    cu, cv = (kind % 4 + 0.5) / 4.0, (kind // 4 + 0.5) / 4.0
    rings, sides = 4, 7
    ids = []
    for r in range(rings + 1):
        phi = math.pi * r / rings
        ring = []
        for k in range(sides):
            a = math.tau * k / sides
            p = (centre[0] + radius * math.sin(phi) * math.cos(a), centre[1] - radius * squash * math.cos(phi),
                 centre[2] + radius * math.sin(phi) * math.sin(a))
            uv = (cu + 0.09 * math.sin(phi) * math.cos(a), cv + 0.09 * math.sin(phi) * math.sin(a))
            ring.append((b.vert(p), uv))
        ids.append(ring)
    for r in range(rings):
        for k in range(sides):
            k1 = (k + 1) % sides
            a0, a1 = ids[r][k], ids[r][k1]
            c0, c1 = ids[r + 1][k], ids[r + 1][k1]
            b.face([a0[0], a1[0], c1[0], c0[0]], [a0[1], a1[1], c1[1], c0[1]])


def produce() -> lib.Builder:
    """Heaps of fruit and vegetables in the two open crates and on the counter, each piece on
    its kind's cell of the atlas."""
    b = lib.Builder("produce")
    for crate_i, (cx, kinds) in enumerate(((-1.2, (0, 2, 7)), (0.0, (1, 3, 5)))):
        for k in range(18):
            u = lib.hash01(701, crate_i, k)
            v = lib.hash01(703, crate_i, k)
            layer = k // 9
            x = cx - 0.24 + 0.48 * u
            z = 0.84 + 0.32 * v
            r = 0.05 + 0.02 * lib.hash01(707, crate_i, k)
            _fruit(b, (x, 1.17 + r + layer * 0.06, z), r, kinds[k % 3])
    # Loose on the counter: melons, gourds and a bunch of greens.
    for k, (x, z, r, kind, sq) in enumerate([(0.75, 1.15, 0.14, 5, 0.9), (1.0, 0.95, 0.12, 11, 0.85),
                                             (0.6, 0.85, 0.1, 9, 0.8), (1.3, 1.2, 0.09, 14, 1.4),
                                             (-0.55, 1.2, 0.07, 12, 1.0), (-0.5, 0.9, 0.06, 4, 1.0)]):
        _fruit(b, (x, 1.0 + r * sq, z), r, kind, sq)
    return b


def grill() -> lib.Builder:
    """A charcoal brazier at the counter's end, where the smoke and embers rise: an iron box
    on legs (the lamp atlas's iron) with a bed of coals (its glowing coals)."""
    b = lib.Builder("grill")
    x, z = 1.95, 1.0
    iron = [(0.25, 0.75), (0.25, 0.75), (0.25, 0.75), (0.25, 0.75)]
    for (lo, hi) in [((x - 0.25, 1.0, z - 0.2), (x + 0.25, 1.02, z + 0.2)),
                     ((x - 0.25, 1.02, z - 0.2), (x + 0.25, 1.14, z - 0.18)),
                     ((x - 0.25, 1.02, z + 0.18), (x + 0.25, 1.14, z + 0.2)),
                     ((x - 0.25, 1.02, z - 0.2), (x - 0.23, 1.14, z + 0.2)),
                     ((x + 0.23, 1.02, z - 0.2), (x + 0.25, 1.14, z + 0.2))]:
        before = len(b.faces)
        lib.box(b, lo, hi, 1.0)
        for f in range(before, len(b.faces)):
            b.uvs[f] = tuple(iron[: len(b.faces[f])])
    # The coals: a lumpy bed on the coal quarter of the atlas.
    n = 6
    ids = []
    for j in range(n + 1):
        row = []
        for i in range(n + 1):
            px = x - 0.22 + 0.44 * i / n
            pz = z - 0.17 + 0.34 * j / n
            py = 1.07 + 0.025 * lib.hash01(711, i, j)
            row.append((b.vert((px, py, pz)), (0.55 + 0.4 * i / n, 0.55 + 0.4 * j / n)))
        ids.append(row)
    for j in range(n):
        for i in range(n):
            a0, a1 = ids[j][i], ids[j][i + 1]
            c0, c1 = ids[j + 1][i], ids[j + 1][i + 1]
            b.face([a0[0], c0[0], c1[0], a1[0]], [a0[1], c0[1], c1[1], a1[1]])
    # A grate over them.
    for k in range(7):
        gx = x - 0.21 + 0.07 * k
        before = len(b.faces)
        lib.box(b, (gx - 0.006, 1.13, z - 0.19), (gx + 0.006, 1.142, z + 0.19), 1.0)
        for f in range(before, len(b.faces)):
            b.uvs[f] = tuple(iron[: len(b.faces[f])])
    return b


# ----- lights -------------------------------------------------------------------------------------


def lantern() -> lib.Builder:
    """A paper lantern 0.27 m across and 0.3 m tall about its middle (the size of the glowing
    balls it replaces), ribbed, between lacquered caps, with a loop on top for the string and a
    tassel below. The paper is the atlas's left three quarters, which glows; the wood its right
    quarter."""
    b = lib.Builder("lantern")
    sides = 16
    rings = 9
    paper_u = 0.75
    pts = []
    for j in range(rings + 1):
        t = j / rings
        y = -0.15 + 0.3 * t
        r = 0.135 * math.sqrt(max(1.0 - (2.0 * t - 1.0) ** 2 * 0.72, 0.0))
        pts.append((r, y, t))
    ids = []
    for (r, y, t) in pts:
        ring = []
        for k in range(sides + 1):
            a = math.tau * k / sides
            # The ribs: the paper bellies out between them.
            rr = r * (1.0 + 0.04 * (0.5 - 0.5 * math.cos(a * sides)))
            ring.append((b.vert((rr * math.cos(a), y, rr * math.sin(a))), (paper_u * k / sides, 1.0 - t)))
        ids.append(ring)
    for j in range(rings):
        for k in range(sides):
            a0, a1 = ids[j][k], ids[j][k + 1]
            c0, c1 = ids[j + 1][k], ids[j + 1][k + 1]
            b.face([a1[0], a0[0], c0[0], c1[0]], [a1[1], a0[1], c0[1], c1[1]])
    wood = lib.Builder("wood")
    lib.lathe(wood, [(0.0, 0.14), (0.06, 0.14), (0.065, 0.165), (0.04, 0.18), (0.0, 0.18)], 12,
              sharp={1, 2}, tile=1.0)
    lib.lathe(wood, [(0.0, -0.18), (0.04, -0.18), (0.065, -0.165), (0.06, -0.14), (0.0, -0.14)], 12,
              sharp={2, 3}, tile=1.0)
    lib.tube(wood, [(0.03 * math.cos(math.tau * k / 8), 0.205 + 0.03 * math.sin(math.tau * k / 8), 0.0)
                    for k in range(8)], 0.006, 4, closed=True)
    lib.lathe(wood, [(0.0, -0.32), (0.022, -0.3), (0.012, -0.2), (0.0, -0.18)], 6, tile=1.0)
    base = len(b.verts)
    b.verts.extend(wood.verts)
    for f in wood.faces:
        b.faces.append(tuple(i + base for i in f))
        b.uvs.append(tuple((0.82 + 0.1 * (k % 2), 0.3 + 0.4 * (k // 2 % 2)) for k in range(len(f))))
        b.mats.append(0)
    return b


def stall_lamp() -> lib.Builder:
    """The lamp under each awning, built along its own axis: the scene turns it to point down,
    so the shade opens towards -Z and the cord leaves towards +Z. An enamelled cone with the
    bulb (which glows) inside it."""
    b = lib.Builder("stall_lamp")
    shade = lib.Builder("shade")
    lib.lathe(shade, [(0.17, -0.06), (0.15, -0.04), (0.06, 0.07), (0.025, 0.1), (0.0, 0.1)], 16,
              sharp={1}, tile=1.0, axis="z")
    lib.lathe(shade, [(0.0, 0.08), (0.06, 0.07), (0.15, -0.04), (0.165, -0.06)], 16, sharp=set(),
              tile=1.0, axis="z", flip=True)
    lib.lathe(shade, [(0.008, 0.1), (0.008, 0.3)], 5, tile=1.0, axis="z")
    bulb = lib.Builder("bulb")
    lib.lathe(bulb, [(0.0, -0.02), (0.04, -0.005), (0.045, 0.03), (0.02, 0.06), (0.0, 0.06)], 10,
              tile=1.0, axis="z")
    for src, uv in ((shade, (0.25, 0.25)), (bulb, (0.75, 0.25))):
        base = len(b.verts)
        b.verts.extend(src.verts)
        for f in src.faces:
            b.faces.append(tuple(i + base for i in f))
            b.uvs.append(tuple(uv for _ in f))
            b.mats.append(0)
    return b


def cables() -> lib.Builder:
    """The cables: one along each row of stalls over their masts, sagging between them, and
    the 24 strings across the aisle from one to the other, through the hooks the lanterns hang
    from."""
    b = lib.Builder("cables")
    for side in (-1, 1):
        path = []
        zs = [-30.0] + STALL_Z + [30.0]
        for a, c in zip(zs, zs[1:]):
            for k in range(8):
                t = k / 8
                z = a + (c - a) * t
                sag = 0.12 * math.sin(math.pi * t) if a != -30.0 and c != 30.0 else 0.0
                path.append((side * CABLE_X, CABLE_Y - sag, z))
        path.append((side * CABLE_X, CABLE_Y, 30.0))
        lib.tube(b, path, 0.01, 4)
    for s in range(STRINGS):
        z = -28.75 + 2.5 * s
        # Where the long cable is at this z.
        path = [(-CABLE_X, _cable_y(z), z)]
        for i in range(LANTERNS_PER_STRING):
            t = i / (LANTERNS_PER_STRING - 1)
            x = -4.75 + 9.5 * t
            path.append((x, lantern_y(t) + 0.215, z))
        path.append((CABLE_X, _cable_y(z), z))
        lib.tube(b, path, 0.006, 4)
    return b


def _cable_y(z: float) -> float:
    zs = [-30.0] + STALL_Z + [30.0]
    for a, c in zip(zs, zs[1:]):
        if a <= z <= c:
            t = (z - a) / (c - a)
            sag = 0.12 * math.sin(math.pi * t) if a != -30.0 and c != 30.0 else 0.0
            return CABLE_Y - sag
    return CABLE_Y


def festoon() -> lib.Builder:
    """Small bulbs strung along the long cables every half metre: decoration only, they glow
    and light nothing (the 500 lights are the lanterns' and the lamps')."""
    b = lib.Builder("festoon")
    for side in (-1, 1):
        z = -29.75
        while z < 30.0:
            y = _cable_y(z) - 0.06
            lib.lathe(b, [(0.0, y - 0.035), (0.022, y - 0.025), (0.025, y), (0.012, y + 0.03),
                          (0.0, y + 0.035)], 6, centre=(side * CABLE_X, 0.0, z), tile=1.0)
            z += 0.5
    for f in range(len(b.faces)):
        b.uvs[f] = tuple((0.75, 0.25) for _ in b.faces[f])
    return b


def signboard() -> lib.Builder:
    """A signboard 1.4 by 0.7 metres standing on the awning's front edge: its face carries the
    whole of a sign's image, its edges and back the board's dark border, and two braces hold it
    back onto the awning."""
    b = lib.Builder("signboard")
    w, h, t = 1.4, 0.7, 0.05
    y0 = 2.95
    z = 1.72
    face = [(-w / 2, y0, z + t / 2), (w / 2, y0, z + t / 2), (w / 2, y0 + h, z + t / 2), (-w / 2, y0 + h, z + t / 2)]
    lib.poly(b, face, 1.0, [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)])
    edge_uv = (0.01, 0.5)
    for pts in ([(w / 2, y0, z - t / 2), (-w / 2, y0, z - t / 2), (-w / 2, y0 + h, z - t / 2), (w / 2, y0 + h, z - t / 2)],
                [(-w / 2, y0 + h, z + t / 2), (w / 2, y0 + h, z + t / 2), (w / 2, y0 + h, z - t / 2), (-w / 2, y0 + h, z - t / 2)],
                [(-w / 2, y0, z - t / 2), (w / 2, y0, z - t / 2), (w / 2, y0, z + t / 2), (-w / 2, y0, z + t / 2)],
                [(-w / 2, y0, z - t / 2), (-w / 2, y0, z + t / 2), (-w / 2, y0 + h, z + t / 2), (-w / 2, y0 + h, z - t / 2)],
                [(w / 2, y0, z + t / 2), (w / 2, y0, z - t / 2), (w / 2, y0 + h, z - t / 2), (w / 2, y0 + h, z + t / 2)]):
        lib.poly(b, pts, 1.0, [edge_uv] * 4)
    for x in (-0.45, 0.45):
        # A brace from the board's back down onto the awning's rafter line.
        before = len(b.faces)
        lib.beam(b, (x, y0 + h - 0.1, z - t / 2), (x, 2.86, 1.2), 0.04, 0.03, (0.0, 1.0, 0.0))
        for f in range(before, len(b.faces)):
            b.uvs[f] = tuple([edge_uv] * len(b.faces[f]))
    return b


# ----- the street ---------------------------------------------------------------------------------


def street() -> lib.Builder:
    """The square, 80 metres across: cobbles from edge to edge, two metres to a repeat of the
    texture, laid on a grid so the setts' rows run along the aisle."""
    b = lib.Builder("street")
    n = 10
    half = 40.0
    ids = []
    for j in range(n + 1):
        row = []
        for i in range(n + 1):
            x = -half + 2 * half * i / n
            z = -half + 2 * half * j / n
            row.append((b.vert((x, 0.0, z)), (x / 2.0, z / 2.0)))
        ids.append(row)
    for j in range(n):
        for i in range(n):
            a0, a1 = ids[j][i], ids[j][i + 1]
            c0, c1 = ids[j + 1][i], ids[j + 1][i + 1]
            b.face([a0[0], c0[0], c1[0], a1[0]], [a0[1], c0[1], c1[1], a1[1]])
    return b
