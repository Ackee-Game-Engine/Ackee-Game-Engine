"""The Ionic column of the porticos.

Palladio gives the Ionic column nine diameters with its base and capital (I quattro libri,
Book I, chapter 16), an Attic base half a diameter high, a shaft diminished by a sixth at the
top, and a capital whose volutes hang about as far below the abacus as the echinus is deep.
This is that column at the villa's size: a lower diameter of two and a half Vicentine feet,
0.89 m, so 8.0 m from the floor of the portico to the top of the abacus. La Rotonda's shafts are
plain, not fluted, and so are these.

The column is one model, placed thirty-two times, and is cooked as virtual geometry: its
triangles are spent on the volutes and the mouldings, where the eye goes, and the cluster
hierarchy takes them away again with distance.
"""

from __future__ import annotations

import math

from lib import VF, Builder, box, lathe, tube

D = 2.5 * VF          # lower diameter, 0.8925 m
R = D / 2
H = 9.0 * D           # with base and capital
BASE_H = 0.5 * D
CAP_H = 0.42 * D      # astragal to the top of the abacus
SHAFT_TOP = H - CAP_H
TOP_R = R * 5.0 / 6.0
SEGMENTS = 64


def base(b: Builder) -> None:
    """The Attic base: a square plinth, then torus, scotia and torus."""
    plinth = 0.17 * D
    half = 0.69 * D
    box(b, (-half, 0.0, -half), (half, plinth, half), tile=1.0, skip="y")
    profile = [(half * 0.98, plinth)]
    # Lower torus.
    for i in range(1, 12):
        a = math.pi * i / 12
        profile.append((R * 1.12 + 0.11 * D * math.sin(a), plinth + 0.07 * D * (1 - math.cos(a))))
    y = plinth + 0.14 * D
    profile.append((R * 1.06, y))
    # Fillet and scotia.
    profile.append((R * 1.06, y + 0.015 * D))
    for i in range(1, 9):
        a = math.pi * i / 8
        profile.append((R * 1.06 - 0.09 * D * math.sin(a), y + 0.015 * D + 0.09 * D * i / 8))
    y = y + 0.105 * D
    profile.append((R * 1.04, y))
    # Upper torus.
    for i in range(1, 10):
        a = math.pi * i / 10
        profile.append((R * 1.02 + 0.07 * D * math.sin(a), y + 0.055 * D * (1 - math.cos(a))))
    y = y + 0.11 * D
    profile.append((R * 1.02, y))
    profile.append((R * 1.0, y + 0.01))
    lathe(b, profile, SEGMENTS, sharp={0, 12, 13, 22}, tile=1.0)


def shaft(b: Builder) -> None:
    """The shaft: straight for its lowest third, then diminishing to five sixths, with the
    swell (entasis) that keeps a long column from looking pinched; an apophyge at the foot and
    an astragal at the neck."""
    y0 = BASE_H
    profile = []
    # The apophyge, curving out to the base's fillet.
    for i in range(0, 5):
        a = (math.pi / 2) * i / 4
        profile.append((R + 0.05 * D * (1 - math.sin(a)), y0 + 0.05 * D * (1 - math.cos(a))))
    length = SHAFT_TOP - 0.08 * D - y0
    for i in range(1, 25):
        t = i / 24
        y = y0 + 0.05 * D + length * t
        if t < 1 / 3:
            r = R
        else:
            k = (t - 1 / 3) / (2 / 3)
            # A gentle curve rather than a cone: Palladio draws it with a bent rule.
            r = R - (R - TOP_R) * (k * k * 0.35 + k * 0.65)
        profile.append((r, y))
    # The neck flare and the astragal.
    yt = profile[-1][1]
    profile.append((TOP_R * 1.04, yt + 0.02 * D))
    profile.append((TOP_R * 1.04, yt + 0.03 * D))
    for i in range(1, 8):
        a = math.pi * i / 8
        profile.append((TOP_R * 1.04 + 0.04 * D * math.sin(a), yt + 0.03 * D + 0.05 * D * i / 8))
    profile.append((TOP_R * 1.02, SHAFT_TOP))
    lathe(b, profile, SEGMENTS, sharp={len(profile) - 10, len(profile) - 9}, tile=1.0)


def capital(b: Builder) -> None:
    """The Ionic capital: echinus with eggs, the channel, two volutes on each face joined on
    the sides by the bolsters, and the abacus over all."""
    y0 = SHAFT_TOP
    # Echinus: an ovolo from the neck out under the volutes.
    profile = [(TOP_R * 1.0, y0)]
    for i in range(1, 9):
        a = (math.pi / 2) * i / 8
        profile.append((TOP_R + 0.12 * D * math.sin(a), y0 + 0.13 * D * (1 - math.cos(a)) + 0.02 * D * i / 8))
    profile.append((TOP_R + 0.12 * D, y0 + 0.17 * D))
    profile.append((0.0, y0 + 0.17 * D))
    lathe(b, profile, SEGMENTS, sharp={8, 9}, tile=1.0)
    # The eggs: a ring of sixteen, half sunk into the echinus.
    for k in range(16):
        a = math.tau * (k + 0.5) / 16
        cx = (TOP_R + 0.09 * D) * math.cos(a)
        cz = -(TOP_R + 0.09 * D) * math.sin(a)
        egg = []
        for i in range(7):
            t = i / 6
            egg.append((0.032 * D * math.sin(math.pi * t) ** 0.8, y0 + 0.03 * D + 0.12 * D * t))
        lathe(b, egg, 10, centre=(cx, 0.0, cz), tile=1.0)

    # The volute block: the channel's face front and back, the bolsters at the sides.
    eye_x = 0.52 * D
    eye_y = y0 + 0.02 * D
    face_z = 0.34 * D
    top = y0 + 0.24 * D
    vol_r = 0.23 * D
    for zs in (1.0, -1.0):
        z = face_z * zs
        # The channel between the volutes, a shallow band under the abacus.
        x0, x1 = -eye_x, eye_x
        band = Builder("band")
        box(band, (x0, eye_y + vol_r * 0.55, min(z, z - 0.02 * zs)), (x1, top,
                                                                       max(z, z - 0.02 * zs)))
        b.extend(band)
        for side in (1.0, -1.0):
            cx = side * eye_x
            # The volute's disc, a short cylinder with its face to the front.
            disc = []
            disc.append((0.0, -0.02 * D))
            disc.append((vol_r, -0.02 * D))
            disc.append((vol_r, 0.0))
            disc.append((0.0, 0.0))
            lathe(b, [(p[0], z + zs * p[1]) for p in disc], 40, centre=(cx, eye_y, 0.0),
                  sharp={1, 2}, axis="z", flip=zs < 0, tile=1.0)
            # The raised fillet of the scroll: a tube along the spiral, standing proud of the
            # disc, two and three quarter turns in to the eye.
            pts = []
            n = 160
            for i in range(n + 1):
                t = i / n
                theta = math.pi / 2 + side * t * 2.75 * math.tau
                r = vol_r * (1.0 - 0.82 * t) ** 1.1
                pts.append((cx + r * math.cos(theta), eye_y + r * math.sin(theta),
                            z + zs * 0.012 * D))
            radii = [0.022 * D * (1.0 - 0.6 * i / n) for i in range(n + 1)]
            tube(b, pts, radii, 8, tile=1.0)
            # The eye.
            lathe(b, [(0.0, 0.0), (0.035 * D, 0.0), (0.035 * D, 0.025 * D), (0.0, 0.035 * D)],
                  16, centre=(cx, eye_y, z), axis="z", flip=zs < 0, sharp={1, 2}, tile=1.0)
    # The bolsters (pulvini): along Z on each side, waisted by the balteus in the middle.
    for side in (1.0, -1.0):
        prof = []
        for i in range(17):
            t = i / 16
            zz = -face_z + 2 * face_z * t
            waist = 1.0 - 0.22 * math.exp(-((t - 0.5) / 0.12) ** 2)
            prof.append((vol_r * 0.98 * waist, zz))
        lathe(b, prof, 32, centre=(side * eye_x, eye_y, 0.0), axis="z", tile=1.0)
        # Bands of the balteus.
        for t in (0.42, 0.58):
            zz = -face_z + 2 * face_z * t
            ring = []
            for k in range(33):
                a = math.tau * k / 32
                ring.append((side * eye_x + vol_r * 0.86 * math.cos(a),
                             eye_y + vol_r * 0.86 * math.sin(a), zz))
            tube(b, ring[:-1], 0.012 * D, 6, closed=True, tile=1.0)
    # The abacus: a thin square slab with an ovolo under its edge.
    half = 0.62 * D
    box(b, (-half, top, -half * 0.86), (half, top + 0.07 * D, half * 0.86), tile=1.0)
    box(b, (-half * 1.03, top + 0.07 * D, -half * 0.89), (half * 1.03, CAP_H + SHAFT_TOP,
                                                           half * 0.89), tile=1.0)


def column() -> Builder:
    b = Builder("column")
    base(b)
    shaft(b)
    capital(b)
    return b
