"""The props: one for each material extension the villa shows, plus the table they stand on
and the cypresses of the garden.

Each prop is one model whose first material slot is the one the extension is about -- the
cabinet's lacquer, the armillary's chrome, the decanter's glass, the sofa's velvet, the
candles' wax, the bowl's thin film -- because a scene's `material` dresses a model's first
slot and leaves the rest to the model. The extension's own numbers live in the scene, beside
the comment that says what each one shows; the slots after the first (brass, gilt wood, the
wicks) are plain metallic-roughness and come from the model.
"""

from __future__ import annotations

import math

from lib import Builder, add, cross, dot, hash01, lathe, mul, norm, sub, tube

# Material slots: (name, base colour, roughness, metallic).
LACQUER = ("Lacquer", (0.42, 0.03, 0.05, 1.0), 0.34, 0.0)
BRASS = ("Brass", (0.86, 0.62, 0.3, 1.0), 0.32, 1.0)
CHROME = ("Chrome", (0.95, 0.95, 0.96, 1.0), 0.04, 1.0)
BRONZE = ("Bronze", (0.42, 0.28, 0.16, 1.0), 0.45, 1.0)
GLASS = ("GreenGlass", (0.25, 0.85, 0.42, 0.35), 0.03, 0.0)
VELVET = ("Velvet", (0.11, 0.07, 0.16, 1.0), 0.9, 0.0)
GILT = ("GiltWood", (0.7, 0.5, 0.22, 1.0), 0.42, 0.85)
WAX = ("Wax", (0.95, 0.9, 0.78, 1.0), 0.55, 0.0)
WICK = ("Wick", (0.05, 0.04, 0.03, 1.0), 0.9, 0.0)
FILM = ("ThinFilm", (0.72, 0.73, 0.74, 1.0), 0.14, 1.0)
MARBLE = ("Marble", (0.8, 0.78, 0.74, 1.0), 0.22, 0.0)
FOLIAGE = ("Foliage", (0.04, 0.08, 0.03, 1.0), 0.85, 0.0)


def rounded_box(b: Builder, lo, hi, r: float, steps: tuple[float, ...] = (0.0, 0.2, 0.45, 0.72,
                                                                          1.0)) -> None:
    """A box with its edges and corners rounded to radius `r`: each face a grid that is flat
    in the middle and wraps round the rim, so the box shades as one soft object."""
    inner_lo = tuple(lo[i] + r for i in range(3))
    inner_hi = tuple(hi[i] - r for i in range(3))

    def samples(a: float, c: float) -> list[float]:
        head = [a + r * s for s in steps]
        tail = [c - r * s for s in reversed(steps)]
        return head + tail

    def project(p):
        q = tuple(min(max(p[i], inner_lo[i]), inner_hi[i]) for i in range(3))
        d = sub(p, q)
        length = math.sqrt(dot(d, d))
        if length < 1e-9:
            return p
        return add(q, mul(d, r / length))

    for axis in range(3):
        for sign in (-1.0, 1.0):
            u_axis = (axis + 1) % 3
            v_axis = (axis + 2) % 3
            us = samples(lo[u_axis], hi[u_axis])
            vs = samples(lo[v_axis], hi[v_axis])
            fixed = hi[axis] if sign > 0 else lo[axis]
            grid = []
            for u in us:
                row = []
                for v in vs:
                    p = [0.0, 0.0, 0.0]
                    p[axis] = fixed
                    p[u_axis] = u
                    p[v_axis] = v
                    row.append(b.vert(project(tuple(p))))
                grid.append(row)
            normal = [0.0, 0.0, 0.0]
            normal[axis] = sign
            for i in range(len(us) - 1):
                for j in range(len(vs) - 1):
                    idx = [grid[i][j], grid[i + 1][j], grid[i + 1][j + 1], grid[i][j + 1]]
                    a, c, d = b.verts[idx[0]], b.verts[idx[1]], b.verts[idx[3]]
                    n = cross(sub(c, a), sub(d, a))
                    if dot(n, tuple(normal)) < 0:
                        idx = list(reversed(idx))
                    uv = [(us[i] * 2, vs[j] * 2), (us[i + 1] * 2, vs[j] * 2),
                          (us[i + 1] * 2, vs[j + 1] * 2), (us[i] * 2, vs[j + 1] * 2)]
                    if dot(n, tuple(normal)) < 0:
                        uv = list(reversed(uv))
                    b.face(idx, uv)


def cabinet() -> tuple[Builder, list]:
    """A Venetian lacquered cabinet: a two-door case over a drawer on short turned feet, red
    lacquer, with brass escutcheons and handles. 1.3 m wide and 1.2 m tall."""
    b = Builder("cabinet")
    w, d = 0.65, 0.27
    b.material = 0
    rounded_box(b, (-w, 0.16, -d), (w, 1.12, d), 0.012)
    rounded_box(b, (-w - 0.035, 1.12, -d - 0.03), (w + 0.035, 1.18, d + 0.035), 0.012)
    rounded_box(b, (-w - 0.02, 0.12, -d - 0.02), (w + 0.02, 0.2, d + 0.025), 0.01)
    # Raised door panels and the drawer front, proud of the case.
    for x0, x1 in ((-w + 0.06, -0.025), (0.025, w - 0.06)):
        rounded_box(b, (x0, 0.46, d - 0.01), (x1, 1.06, d + 0.02), 0.008)
    rounded_box(b, (-w + 0.06, 0.24, d - 0.01), (w - 0.06, 0.4, d + 0.02), 0.008)
    b.material = 1
    for x in (-0.06, 0.06):
        lathe(b, [(0.0, 0.0), (0.012, 0.0), (0.012, 0.012), (0.02, 0.025), (0.0, 0.035)], 16,
              centre=(x, 0.76, d + 0.02), axis="z", sharp={1, 2}, tile=1.0)
    lathe(b, [(0.0, 0.0), (0.016, 0.0), (0.016, 0.01), (0.026, 0.024), (0.0, 0.03)], 16,
          centre=(0.0, 0.32, d + 0.02), axis="z", sharp={1, 2}, tile=1.0)
    for sx in (-1.0, 1.0):
        for sz in (-1.0, 1.0):
            foot = [(0.0, 0.0), (0.035, 0.0), (0.045, 0.03), (0.03, 0.07), (0.04, 0.1),
                    (0.05, 0.12), (0.0, 0.12)]
            lathe(b, foot, 16, centre=(sx * (w - 0.06), 0.0, sz * (d - 0.05)), tile=1.0)
    return b, [LACQUER, BRASS]


def armillary() -> tuple[Builder, list]:
    """An armillary sphere, the rings in polished chrome: meridian, equator, ecliptic, the two
    tropics and the polar axis, about a small globe. Half a metre across. It turns on its
    stand, which is a separate model, so the rings catch the sun as it goes round."""
    b = Builder("armillary")
    R = 0.25
    tilt = math.radians(23.44)

    def ring(radius: float, height: float, normal, sides: int = 96, thick: float = 0.008):
        n = norm(normal)
        ref = (1.0, 0.0, 0.0) if abs(n[0]) < 0.9 else (0.0, 0.0, 1.0)
        u = norm(cross(n, ref))
        v = cross(n, u)
        pts = []
        for k in range(sides):
            a = math.tau * k / sides
            pts.append(add(add(mul(u, math.cos(a) * radius), mul(v, math.sin(a) * radius)),
                           mul(n, height)))
        tube(b, pts, thick, 10, closed=True, tile=1.0)

    axis = (math.sin(tilt) * 0.0, math.cos(0.0), 0.0)
    ring(R, 0.0, (0.0, 0.0, 1.0), thick=0.011)                    # meridian
    ring(R, 0.0, axis)                                              # equator
    ring(R, 0.0, (math.sin(tilt), math.cos(tilt), 0.0))             # ecliptic
    for h in (math.sin(tilt) * R, -math.sin(tilt) * R):             # the tropics
        ring(math.cos(tilt) * R, h, axis, thick=0.006)
    ring(R * 0.42, R * 0.906, axis, thick=0.005)                    # arctic
    ring(R * 0.42, -R * 0.906, axis, thick=0.005)                   # antarctic
    tube(b, [(0.0, -R - 0.05, 0.0), (0.0, R + 0.05, 0.0)], 0.006, 10, tile=1.0)
    globe = [(0.0, -0.045)]
    for i in range(1, 12):
        a = -math.pi / 2 + math.pi * i / 12
        globe.append((0.045 * math.cos(a), 0.045 * math.sin(a)))
    globe.append((0.0, 0.045))
    lathe(b, globe, 24, tile=1.0)
    return b, [CHROME]


def armillary_stand() -> tuple[Builder, list]:
    """The armillary's bronze stand: a moulded foot, a turned stem and a cup the sphere's
    axis sits in."""
    b = Builder("armillary_stand")
    prof = [(0.0, 0.0), (0.14, 0.0), (0.14, 0.02), (0.11, 0.05), (0.06, 0.07), (0.035, 0.1),
            (0.03, 0.22), (0.045, 0.26), (0.03, 0.3), (0.025, 0.36), (0.06, 0.4), (0.07, 0.42),
            (0.0, 0.42)]
    lathe(b, prof, 32, sharp={1, 2}, tile=1.0)
    return b, [BRONZE]


def decanter() -> tuple[Builder, list]:
    """A green glass decanter with its stopper, blown thin: an outer and an inner skin, so
    the glass has a wall for the light to pass through twice."""
    b = Builder("decanter")
    t = 0.004
    outer = [(0.0, 0.0), (0.06, 0.0), (0.085, 0.01), (0.1, 0.05), (0.102, 0.1), (0.092, 0.15),
             (0.06, 0.2), (0.032, 0.235), (0.024, 0.27), (0.024, 0.31), (0.032, 0.32)]
    inner = [(r - t if r > t else 0.0, h + (t if i == 0 else 0.0)) for i, (r, h) in
             enumerate(outer)]
    profile = outer + [(outer[-1][0] - t, outer[-1][1])] + list(reversed(inner[1:-1])) + [
        (0.0, t)]
    lathe(b, profile, 48, sharp={10, 11}, tile=1.0)
    stopper = [(0.0, 0.28), (0.018, 0.28), (0.02, 0.32), (0.03, 0.335), (0.042, 0.36),
               (0.03, 0.385), (0.0, 0.392)]
    lathe(b, stopper, 32, tile=1.0)
    return b, [GLASS]


def bowl() -> tuple[Builder, list]:
    """A shallow footed bowl with an iridescent finish, 0.34 m across."""
    b = Builder("bowl")
    t = 0.004
    outer = [(0.0, 0.0), (0.055, 0.0), (0.06, 0.008), (0.045, 0.02), (0.05, 0.03)]
    for i in range(1, 11):
        a = (math.pi / 2) * i / 10
        outer.append((0.05 + 0.12 * math.sin(a), 0.03 + 0.07 * (1 - math.cos(a))))
    outer.append((0.172, 0.105))
    inner = []
    for i in range(10, 0, -1):
        a = (math.pi / 2) * i / 10
        inner.append((0.05 + (0.12 - t) * math.sin(a), 0.03 + t + 0.07 * (1 - math.cos(a))))
    inner.append((0.0, 0.03 + t))
    lathe(b, outer + inner, 64, sharp={1, 2, 3, 4, 15, 16}, tile=1.0)
    return b, [FILM]


def sofa() -> tuple[Builder, list]:
    """A settee in purple velvet: a deep seat cushion, a back, two scrolled arms, on a gilt
    frame with turned legs. 1.9 m long."""
    b = Builder("sofa")
    L, D = 0.95, 0.42
    b.material = 0
    rounded_box(b, (-L + 0.12, 0.36, -D + 0.12), (L - 0.12, 0.52, D - 0.02), 0.07)
    rounded_box(b, (-L + 0.06, 0.48, -D), (L - 0.06, 0.98, -D + 0.18), 0.08)
    for sx in (-1.0, 1.0):
        x0, x1 = sorted((sx * (L - 0.18), sx * (L + 0.02)))
        rounded_box(b, (x0, 0.34, -D), (x1, 0.66, D), 0.08)
        # The scroll on the arm's front.
        lathe(b, [(0.0, 0.0), (0.09, 0.0), (0.11, 0.02), (0.11, 0.1), (0.09, 0.12), (0.0, 0.12)],
              24, centre=((x0 + x1) / 2 - 0.06, 0.6, D - 0.1), axis="x", tile=1.0)
    b.material = 1
    rounded_box(b, (-L - 0.01, 0.24, -D - 0.01), (L + 0.03, 0.36, D + 0.02), 0.02)
    for sx in (-1.0, 1.0):
        for sz in (-1.0, 1.0):
            leg = [(0.0, 0.0), (0.025, 0.0), (0.03, 0.03), (0.022, 0.08), (0.035, 0.14),
                   (0.03, 0.2), (0.04, 0.24), (0.0, 0.24)]
            lathe(b, leg, 16, centre=(sx * (L - 0.04), 0.0, sz * (D - 0.05)), tile=1.0)
    # A carved crest rail along the top of the back.
    tube(b, [(-L + 0.05, 1.0, -D + 0.06)] + [
        (-L + 0.05 + (2 * L - 0.1) * i / 24, 1.0 + 0.06 * math.sin(math.pi * i / 24), -D + 0.06)
        for i in range(1, 24)] + [(L - 0.05, 1.0, -D + 0.06)], 0.025, 10, tile=1.0)
    return b, [VELVET, GILT]


def candelabrum() -> tuple[Builder, list]:
    """A brass candelabrum with three wax candles, standing on the floor: 1.5 m to the top of
    the middle candle."""
    b = Builder("candelabrum")
    b.material = 0
    tops = [(0.0, 1.32, 0.0), (-0.2, 1.22, 0.0), (0.2, 1.22, 0.0)]
    for i, (x, y, z) in enumerate(tops):
        h = 0.22 + 0.04 * hash01(31, i)
        prof = [(0.0, 0.0), (0.024, 0.0), (0.024, h - 0.01), (0.021, h), (0.008, h + 0.004),
                (0.0, h + 0.003)]
        lathe(b, prof, 24, centre=(x, y, z), tile=1.0)
        # A drip down the side.
        tube(b, [(x + 0.022, y + h - 0.02 - 0.03 * k, z + 0.004 * k) for k in range(5)],
             [0.006, 0.006, 0.005, 0.004, 0.003], 8, tile=1.0)
    b.material = 1
    base = [(0.0, 0.0), (0.16, 0.0), (0.16, 0.02), (0.12, 0.05), (0.06, 0.08), (0.03, 0.12),
            (0.025, 0.4), (0.04, 0.45), (0.025, 0.5), (0.022, 0.9), (0.035, 0.95), (0.02, 1.0),
            (0.02, 1.2), (0.0, 1.2)]
    lathe(b, base, 32, sharp={1, 2}, tile=1.0)
    for (x, y, z) in tops:
        cup = [(0.0, -0.02), (0.012, -0.02), (0.035, 0.0), (0.04, 0.008), (0.026, 0.004),
               (0.0, 0.004)]
        lathe(b, cup, 24, centre=(x, y, z), tile=1.0)
    for sx in (-1.0, 1.0):
        pts = []
        for k in range(13):
            t = k / 12
            pts.append((sx * 0.2 * t, 1.05 + 0.17 * t - 0.12 * math.sin(math.pi * t), 0.0))
        tube(b, pts, 0.012, 10, tile=1.0)
    b.material = 2
    for (x, y, z) in tops:
        h = 0.22 + 0.04 * hash01(31, tops.index((x, y, z)))
        tube(b, [(x, y + h, z), (x + 0.002, y + h + 0.018, z)], 0.0018, 6, tile=1.0)
    return b, [WAX, BRASS, WICK]


def table() -> tuple[Builder, list]:
    """A marble table for the portico: a moulded top on two turned pedestals."""
    b = Builder("table")
    rounded_box(b, (-0.8, 0.82, -0.4), (0.8, 0.88, 0.4), 0.015)
    rounded_box(b, (-0.74, 0.76, -0.34), (0.74, 0.82, 0.34), 0.012)
    for sx in (-1.0, 1.0):
        prof = [(0.0, 0.0), (0.2, 0.0), (0.2, 0.06), (0.14, 0.1), (0.1, 0.18), (0.13, 0.36),
                (0.12, 0.5), (0.07, 0.64), (0.09, 0.7), (0.15, 0.74), (0.15, 0.77), (0.0, 0.77)]
        lathe(b, prof, 32, centre=(sx * 0.52, 0.0, 0.0), sharp={1, 2, 9, 10}, tile=1.0)
    return b, [MARBLE]


def cypress(seed: int = 7) -> tuple[Builder, list]:
    """An Italian cypress, eleven metres tall: a narrow flame of foliage, bumped by a
    deterministic hash so its outline is not a cone."""
    b = Builder("cypress")
    rings = 28
    sides = 20
    height = 11.0
    prof = []
    for i in range(rings + 1):
        t = i / rings
        r = 1.05 * (math.sin(math.pi * min(t * 1.08, 1.0)) ** 0.7) * (1.0 - 0.55 * t)
        prof.append((max(r, 0.0), 0.4 + t * height))
    grid = []
    for i, (r, y) in enumerate(prof):
        row = []
        for k in range(sides):
            a = math.tau * k / sides
            bump = 0.82 + 0.36 * hash01(seed, i, k)
            rr = r * bump
            row.append(b.vert((rr * math.cos(a), y + 0.15 * (hash01(seed + 1, i, k) - 0.5),
                               -rr * math.sin(a))))
        grid.append(row)
    for i in range(rings):
        for k in range(sides):
            k1 = (k + 1) % sides
            b.face([grid[i][k], grid[i][k1], grid[i + 1][k1], grid[i + 1][k]],
                   [(k / sides * 4, -i / rings * 8), ((k + 1) / sides * 4, -i / rings * 8),
                    ((k + 1) / sides * 4, -(i + 1) / rings * 8), (k / sides * 4, -(i + 1) / rings * 8)])
    top = b.vert((0.0, 0.4 + height + 0.3, 0.0))
    for k in range(sides):
        k1 = (k + 1) % sides
        b.face([grid[-1][k], grid[-1][k1], top], [(0, 0), (1, 0), (0.5, 1)])
    bottom = b.vert((0.0, 0.3, 0.0))
    for k in range(sides):
        k1 = (k + 1) % sides
        b.face([grid[0][k1], grid[0][k], bottom], [(0, 0), (1, 0), (0.5, 1)])
    return b, [FOLIAGE]


ALL = {
    "cabinet": cabinet,
    "armillary": armillary,
    "armillary_stand": armillary_stand,
    "decanter": decanter,
    "bowl": bowl,
    "sofa": sofa,
    "candelabrum": candelabrum,
    "table": table,
    "cypress": cypress,
}
