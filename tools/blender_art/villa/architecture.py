"""The villa itself: the block on its podium, the four porticos, the roof, drum and dome, the
round hall with its balcony, the south passage the tour walks down, and the garden terrace.

The plan follows La Rotonda as Palladio printed it (I quattro libri, Book II, chapter 3) at the
proportions recorded in `samples/villa_assets/reference/README.md`: a square block with a round
hall thirty Vicentine feet across at its centre, a hexastyle Ionic portico on each face raised
on the podium and reached by a full-width flight of steps, and the hall rising through the house
to a dome with an oculus. The dome outside is Scamozzi's lower one, stepped at its base, as
built, rather than the hemisphere of the woodcut.

Everything is in the engine's frame: the piano nobile's floor is y = 0, the garden is
`GROUND`, the south front is the plane z = 0 and the hall's centre is (0, 0, -BLOCK_HALF).
Each surface goes into the builder of the material it wears; the build writes one model per
material, so a model has one material slot and its textures come from the material file the
scene names.
"""

from __future__ import annotations

import math

import orders
from lib import (VF, Builder, add, beam, box, lathe, poly, poly_facing, ring_wall_with_holes,
                 rot_y, sub, sweep, wall_with_holes)

BLOCK_HALF = 33 * VF               # 11.78 m: the block is 66 feet square
HALL_R = 15 * VF                   # 5.355 m: the 30-foot hall
HALL_C = (0.0, 0.0, -BLOCK_HALF)
GROUND = -10 * VF                  # the podium is ten feet high
COL_H = orders.H                   # 8.03 m
ENT_H = 1.8                        # architrave, frieze and cornice
EAVE = COL_H + ENT_H               # 9.83 m
FRIEZE_TOP = COL_H + 1.15
PZ = 6.4                           # the front row of columns, on its axis
COL_X = (-7.7, -4.8, -1.9, 1.9, 4.8, 7.7)
SIDE_Z = 3.5                       # the return columns
ENT_X = 8.45                       # the entablature's half-width
STYLO_Z = PZ + 0.75                # the front edge of the portico's floor
STAIR_HALF = 6.2                   # the flight is 12.4 m wide between its walls
CHEEK_T = 0.9
RISERS = 21
RISE = -GROUND / RISERS
TREAD = 0.34
STAIR_END = STYLO_Z + (RISERS - 1) * TREAD
PED_RISE = 2.9                     # the pediment's height over the cornice
DOOR_HALF = 1.2
DOOR_H = 4.8
PASSAGE_HALF = HALL_R * math.sin(math.radians(3 * 360 / 64))  # 1.554 m
PASSAGE_WALL = 4.6
WALL_T = 0.9
HALL_WALL_T = 0.8
BALCONY_Y = 8.6
DOME_SPRING = 11.0
OCULUS_R = 0.9
DRUM_R = 7.0
SEGMENTS = 64

MATERIALS = ["plaster", "stone", "roof", "paving", "terrazzo", "fresco_wall", "fresco_dome",
             "doors", "shutters", "lawn", "gravel", "oculus"]


def builders() -> dict[str, Builder]:
    return {name: Builder("villa_" + name) for name in MATERIALS}


def around(p, degrees: float):
    """A point turned about the hall's vertical axis."""
    q = sub(p, HALL_C)
    return add(rot_y(q, degrees), HALL_C)


# ----- the entablature and the cornices ------------------------------------------------------


def entablature_profile(front: float, back: float) -> list[tuple[float, float]]:
    """The Ionic entablature's section: out from the line it runs along (positive to the
    outside), up from the top of the capitals. Walked from the inner soffit out and up the
    face and back over the top, so it closes on the inner face."""
    a = front
    return [
        (back, 0.0), (a, 0.0),                    # soffit
        (a, 0.18), (a + 0.03, 0.18), (a + 0.03, 0.36), (a + 0.06, 0.36), (a + 0.06, 0.56),
        (a + 0.1, 0.6),                           # the three fasciae and the cap
        (a - 0.02, 0.6), (a - 0.02, 1.15),        # frieze
        (a + 0.05, 1.18), (a + 0.12, 1.3), (a + 0.3, 1.36), (a + 0.36, 1.42),  # bed mould
        (a + 0.66, 1.46), (a + 0.68, 1.62),       # corona
        (a + 0.78, 1.7), (a + 0.86, 1.8),         # cyma
        (back, 1.8), (back, 0.0),
    ]


def cornice_profile(base: float) -> list[tuple[float, float]]:
    """The block's main cornice where no portico stands: from the frieze's top out over the
    wall and back into the roof."""
    return [
        (base - 0.02, 0.0), (base + 0.05, 0.03), (base + 0.12, 0.15), (base + 0.3, 0.21),
        (base + 0.36, 0.27), (base + 0.66, 0.31), (base + 0.68, 0.47), (base + 0.78, 0.55),
        (base + 0.86, 0.65), (base - 0.6, 0.65),
    ]


def string_course(b: Builder, y: float, half: float, height: float, proj: float) -> None:
    path = [(-half, half), (half, half), (half, -half), (-half, -half)]
    path = [(x, z + HALL_C[2]) for (x, z) in path]
    prof = [(-0.05, 0.0), (proj, 0.0), (proj, height * 0.7), (proj * 0.5, height),
            (-0.05, height)]
    sweep(b, prof, path, y, closed=True, tile=1.0)


# ----- the block ------------------------------------------------------------------------------


def face_holes() -> tuple[list, list]:
    """The south face's openings, as (x0, x1, y0, y1) in metres along the face from its west
    end: the main storey's and the mezzanine's windows and, under the portico, the door."""
    main = []
    for x in (-10.1, -4.8, 4.8, 10.1):
        main.append((x - 0.62, x + 0.62, 1.0, 3.6))
        main.append((x - 0.5, x + 0.5, 5.4, 6.6))
    main.append((-DOOR_HALF, DOOR_HALF, 0.0, DOOR_H))
    basement = [(x - 0.45, x + 0.45, GROUND + 1.0, GROUND + 2.0) for x in (-10.1, 10.1)]
    return main, basement


def block_face(m: dict[str, Builder], turn: float) -> None:
    """One face of the block, built facing south and turned into place. The south door opens
    on the passage the tour walks down; the other three are shut."""
    tmp = builders()
    main, basement = face_holes()
    origin = (-BLOCK_HALF, 0.0, 0.0)
    shifted = [(x0 + BLOCK_HALF, x1 + BLOCK_HALF, y0, y1) for (x0, x1, y0, y1) in main]
    windows = {i for i, h in enumerate(main) if h[2] > 0.0}
    door = {i for i, h in enumerate(main) if h[2] == 0.0}
    wall_with_holes(tmp["plaster"], origin, (1.0, 0.0, 0.0), 2 * BLOCK_HALF, 0.0, FRIEZE_TOP,
                    shifted, tile=2.0, reveal=0.32, reveal_builder=tmp["stone"],
                    back_builder=tmp["shutters"], revealed=windows)
    if turn != 0.0:
        wall_with_holes(Builder("unused"), origin, (1.0, 0.0, 0.0), 2 * BLOCK_HALF, 0.0,
                        FRIEZE_TOP, shifted, tile=1.0, reveal=0.5, reveal_builder=tmp["stone"],
                        back_builder=tmp["doors"], revealed=door)
    # The basement shows only beyond the portico's podium.
    for (xa, xb) in ((-BLOCK_HALF, -ENT_X), (ENT_X, BLOCK_HALF)):
        holes = [(x0 - xa, x1 - xa, y0, y1) for (x0, x1, y0, y1) in basement if xa < x0 < xb]
        wall_with_holes(tmp["plaster"], (xa, 0.0, 0.0), (1.0, 0.0, 0.0), xb - xa, GROUND, 0.0,
                        holes, tile=2.0, reveal=0.25, reveal_builder=tmp["stone"],
                        back_builder=tmp["shutters"])
    st = tmp["stone"]
    # Window surrounds: an architrave round each, a sill, and over the main storey's a
    # cornice on consoles.
    for (x0, x1, y0, y1) in main:
        if y0 == 0.0:
            continue
        w = 0.14
        box(st, (x0 - w, y0 - 0.02, 0.0), (x0, y1 + w, 0.07))
        box(st, (x1, y0 - 0.02, 0.0), (x1 + w, y1 + w, 0.07))
        box(st, (x0, y1, 0.0), (x1, y1 + w, 0.07))
        box(st, (x0 - w - 0.05, y0 - 0.12, 0.0), (x1 + w + 0.05, y0, 0.16))
        if y0 == 1.0:
            box(st, (x0 - w - 0.12, y1 + w + 0.26, 0.0), (x1 + w + 0.12, y1 + w + 0.4, 0.26))
            box(st, (x0 - w - 0.06, y1 + w, 0.0), (x0 - w + 0.06, y1 + w + 0.26, 0.18))
            box(st, (x1 + w - 0.06, y1 + w, 0.0), (x1 + w + 0.06, y1 + w + 0.26, 0.18))
    # The door's surround and its cornice.
    w = 0.3
    box(st, (-DOOR_HALF - w, 0.0, 0.0), (-DOOR_HALF, DOOR_H + w, 0.1))
    box(st, (DOOR_HALF, 0.0, 0.0), (DOOR_HALF + w, DOOR_H + w, 0.1))
    box(st, (-DOOR_HALF, DOOR_H, 0.0), (DOOR_HALF, DOOR_H + w, 0.1))
    box(st, (-DOOR_HALF - w - 0.2, DOOR_H + w + 0.1, 0.0), (DOOR_HALF + w + 0.2,
                                                             DOOR_H + w + 0.32, 0.36))
    # The pilasters (antae) where the portico meets the wall.
    for x in (-7.7, 7.7):
        box(st, (x - 0.44, 0.0, 0.0), (x + 0.44, COL_H, 0.12))
        box(st, (x - 0.52, 0.0, 0.0), (x + 0.52, 0.45, 0.2))
        box(st, (x - 0.52, COL_H - 0.36, 0.0), (x + 0.52, COL_H, 0.2))
    for name, src in tmp.items():
        for f, uv, mat in zip(src.faces, src.uvs, src.mats):
            pts = [around(src.verts[i], turn) for i in f]
            poly(m[name], pts, tile=_tile(name))


def _tile(name: str) -> float:
    return {"plaster": 2.0, "stone": 1.0, "roof": 2.0, "paving": 3.6, "terrazzo": 2.0,
            "doors": 1.0, "shutters": 1.0, "lawn": 2.0, "gravel": 1.0}.get(name, 1.0)


def block(m: dict[str, Builder]) -> None:
    for turn in (0.0, 90.0, 180.0, 270.0):
        block_face(m, turn)
    st = m["stone"]
    # The base moulding, the string course at the floor, and the main cornice.
    string_course(st, GROUND, BLOCK_HALF, 0.35, 0.12)
    string_course(st, -0.31, BLOCK_HALF, 0.3, 0.1)
    path = [(-BLOCK_HALF, 0.0), (BLOCK_HALF, 0.0), (BLOCK_HALF, -2 * BLOCK_HALF),
            (-BLOCK_HALF, -2 * BLOCK_HALF)]
    sweep(st, cornice_profile(0.0), path, FRIEZE_TOP, closed=True, tile=1.0)
    roof(m)


def roof(m: dict[str, Builder]) -> None:
    """The hipped roof from the cornice up to the drum, the drum with Scamozzi's steps, the
    low dome and the lantern."""
    rf = m["roof"]
    eave = BLOCK_HALF + 0.7
    top_half = DRUM_R + 0.15
    pitch = math.tan(math.radians(24.0))
    y0 = EAVE - 0.05
    y1 = y0 + (eave - top_half) * pitch
    cz = HALL_C[2]
    lo = [(-eave, cz + eave), (eave, cz + eave), (eave, cz - eave), (-eave, cz - eave)]
    hi = [(-top_half, cz + top_half), (top_half, cz + top_half), (top_half, cz - top_half),
          (-top_half, cz - top_half)]
    for i in range(4):
        a, c = lo[i], lo[(i + 1) % 4]
        d, e = hi[(i + 1) % 4], hi[i]
        pts = [(a[0], y0, a[1]), (c[0], y0, c[1]), (d[0], y1, d[1]), (e[0], y1, e[1])]
        mid = ((a[0] + c[0]) * 0.5, 0.0, (a[1] + c[1]) * 0.5 - cz)
        poly_facing(rf, pts, (mid[0], 1.0, mid[2]), tile=2.0)
    pl = m["plaster"]
    st = m["stone"]
    centre = HALL_C
    drum_top = y1 + 1.6
    lathe(pl, [(DRUM_R, y1 - 0.4), (DRUM_R, drum_top)], SEGMENTS, centre=centre, tile=2.0,
          uv_mode="height")
    lathe(st, [(DRUM_R, drum_top), (DRUM_R + 0.2, drum_top + 0.1), (DRUM_R + 0.25, drum_top + 0.25),
               (DRUM_R - 0.3, drum_top + 0.25)], SEGMENTS, centre=centre, sharp={1, 2}, tile=1.0)
    # The steps round the dome's foot.
    y = drum_top + 0.25
    r = DRUM_R - 0.3
    prof = [(r, y)]
    for _ in range(3):
        prof.append((r, y + 0.34))
        r -= 0.36
        prof.append((r, y + 0.34))
        y += 0.34
    lathe(pl, prof, SEGMENTS, centre=centre, sharp=set(range(1, len(prof) - 1)), tile=1.0,
          uv_mode="height")
    # The dome: a segment of a sphere up to the lantern.
    base_r = r
    rise = 2.9
    sphere = (base_r * base_r + rise * rise) / (2 * rise)
    dome = []
    lantern_r = 1.1
    for i in range(17):
        t = i / 16
        rr = base_r + (lantern_r - base_r) * t
        yy = y + math.sqrt(max(sphere * sphere - rr * rr, 0.0)) - (sphere - rise)
        dome.append((rr, yy))
    lathe(rf, dome, SEGMENTS, centre=centre, tile=2.0, uv_mode="height")
    ly = dome[-1][1]
    lathe(pl, [(lantern_r, ly - 0.2), (lantern_r, ly + 1.1)], 32, centre=centre, tile=1.0)
    lathe(st, [(lantern_r, ly + 1.1), (lantern_r + 0.15, ly + 1.2), (lantern_r + 0.15, ly + 1.3),
               (lantern_r - 0.1, ly + 1.3)], 32, centre=centre, sharp={1, 2}, tile=1.0)
    cap = [(lantern_r - 0.1, ly + 1.3)]
    for i in range(1, 9):
        a = (math.pi / 2) * i / 8
        cap.append(((lantern_r - 0.1) * math.cos(a), ly + 1.3 + 0.7 * math.sin(a)))
    lathe(rf, cap, 32, centre=centre, tile=1.0)
    ball = []
    for i in range(9):
        a = -math.pi / 2 + math.pi * i / 8
        ball.append((0.22 * math.cos(a), ly + 2.25 + 0.22 * math.sin(a)))
    lathe(st, ball, 16, centre=centre, tile=1.0)


# ----- the porticos ---------------------------------------------------------------------------


def portico(m: dict[str, Builder], turn: float, columns: list, statues: list) -> None:
    tmp = builders()
    st, pl, pv, rf = tmp["stone"], tmp["plaster"], tmp["paving"], tmp["roof"]
    # The floor and its podium.
    poly(pv, [(-ENT_X, 0.0, STYLO_Z), (ENT_X, 0.0, STYLO_Z), (ENT_X, 0.0, 0.0),
              (-ENT_X, 0.0, 0.0)], tile=3.6)
    box(st, (-ENT_X - 0.05, -0.3, STYLO_Z - 0.05), (ENT_X + 0.05, 0.0, STYLO_Z + 0.05),
        skip="Yz")
    for (x0, x1) in ((-ENT_X, -STAIR_HALF - CHEEK_T), (STAIR_HALF + CHEEK_T, ENT_X)):
        poly_facing(pl, [(x0, GROUND, STYLO_Z), (x1, GROUND, STYLO_Z), (x1, -0.3, STYLO_Z),
                         (x0, -0.3, STYLO_Z)], (0.0, 0.0, 1.0), tile=2.0)
    for x, sgn in ((-ENT_X - 0.05, -1.0), (ENT_X + 0.05, 1.0)):
        poly_facing(pl, [(x, GROUND, 0.0), (x, GROUND, STYLO_Z), (x, 0.0, STYLO_Z),
                         (x, 0.0, 0.0)], (sgn, 0.0, 0.0), tile=2.0)
        box(st, (x - 0.12, GROUND, 0.0), (x + 0.12, GROUND + 0.35, STYLO_Z + 0.12), skip="z")
    box(st, (-ENT_X - 0.12, GROUND, STYLO_Z), (ENT_X + 0.12, GROUND + 0.35, STYLO_Z + 0.12),
        skip="z")
    # The steps, each a stone block, and the walls either side stepping down with them.
    for i in range(RISERS - 1):
        z0 = STYLO_Z + i * TREAD
        top = -(i + 1) * RISE
        box(st, (-STAIR_HALF, top - RISE, z0), (STAIR_HALF, top, z0 + TREAD + 0.03), skip="xX")
    for sx in (-1.0, 1.0):
        x0 = sx * STAIR_HALF
        x1 = sx * (STAIR_HALF + CHEEK_T)
        lo_x, hi_x = min(x0, x1), max(x0, x1)
        # The wall's sloping top runs a metre above the nosings.
        a = (0.0, 1.0, STYLO_Z)
        c = (0.0, GROUND + 1.0 + RISE, STAIR_END)
        n = 10
        for k in range(n):
            za = a[2] + (c[2] - a[2]) * k / n
            zb = a[2] + (c[2] - a[2]) * (k + 1) / n
            ya = a[1] + (c[1] - a[1]) * k / n
            yb = a[1] + (c[1] - a[1]) * (k + 1) / n
            # Faces: outside, inside and the top, as quads down the slope.
            poly_facing(st, [(hi_x if sx > 0 else lo_x, GROUND, za),
                             (hi_x if sx > 0 else lo_x, GROUND, zb),
                             (hi_x if sx > 0 else lo_x, yb, zb),
                             (hi_x if sx > 0 else lo_x, ya, za)], (sx, 0.0, 0.0), tile=1.0)
            poly_facing(st, [(lo_x if sx > 0 else hi_x, GROUND, za),
                             (lo_x if sx > 0 else hi_x, GROUND, zb),
                             (lo_x if sx > 0 else hi_x, yb, zb),
                             (lo_x if sx > 0 else hi_x, ya, za)], (-sx, 0.0, 0.0), tile=1.0)
            poly_facing(st, [(lo_x, ya, za), (hi_x, ya, za), (hi_x, yb, zb), (lo_x, yb, zb)],
                        (0.0, 1.0, (ya - yb) / max(zb - za, 1e-6)), tile=1.0)
        # The wall's end on the portico.
        poly_facing(st, [(lo_x, 0.0, STYLO_Z), (hi_x, 0.0, STYLO_Z), (hi_x, 1.0, STYLO_Z),
                         (lo_x, 1.0, STYLO_Z)], (0.0, 0.0, -1.0), tile=1.0)
        # Coping along the slope.
        beam(st, (0.5 * (lo_x + hi_x), a[1], a[2] - 0.05), (0.5 * (lo_x + hi_x), c[1], c[2]),
             CHEEK_T + 0.12, 0.12)
        # The pedestal at the foot, which carries a statue.
        px = 0.5 * (lo_x + hi_x)
        box(st, (px - 0.65, GROUND, STAIR_END - 0.2), (px + 0.65, GROUND + 1.9, STAIR_END + 1.1))
        box(st, (px - 0.75, GROUND + 1.9, STAIR_END - 0.3), (px + 0.75, GROUND + 2.05,
                                                            STAIR_END + 1.2))
        box(st, (px - 0.75, GROUND, STAIR_END - 0.3), (px + 0.75, GROUND + 0.25,
                                                      STAIR_END + 1.2))
        statues.append((around((px, GROUND + 2.05, STAIR_END + 0.45), turn), turn))
    # The columns: six across the front, one on each side between the front and the wall.
    for x in COL_X:
        columns.append((around((x, 0.0, PZ), turn), turn))
    for x in (COL_X[0], COL_X[-1]):
        columns.append((around((x, 0.0, SIDE_Z), turn), turn))
    # The entablature round the front and the sides, over the column axes.
    path = [(-COL_X[-1], 0.0), (-COL_X[-1], PZ), (COL_X[-1], PZ), (COL_X[-1], 0.0)]
    sweep(st, entablature_profile(0.42, -0.5), path, COL_H, closed=False, tile=1.0, caps=False)
    # The ceiling.
    ceiling = FRIEZE_TOP - 0.02
    poly_facing(pl, [(-ENT_X + 0.3, ceiling, 0.0), (ENT_X - 0.3, ceiling, 0.0),
                     (ENT_X - 0.3, ceiling, PZ + 0.1), (-ENT_X + 0.3, ceiling, PZ + 0.1)],
                (0.0, -1.0, 0.0), tile=2.0)
    for x in COL_X:
        beam(st, (x, FRIEZE_TOP - 0.35, PZ - 0.5), (x, FRIEZE_TOP - 0.35, 0.0), 0.5, 0.35)
    # The pediment: the tympanum set back, the raking cornices, the roof behind.
    zf = PZ + 0.42
    apex = EAVE + PED_RISE
    poly_facing(pl, [(-ENT_X - 0.3, EAVE, zf - 0.1), (ENT_X + 0.3, EAVE, zf - 0.1),
                     (0.0, apex + 0.1, zf - 0.1)], (0.0, 0.0, 1.0), tile=2.0)
    box(st, (-ENT_X, EAVE - 0.1, zf - 0.6), (ENT_X, EAVE + 0.05, zf + 0.25))
    for sx in (-1.0, 1.0):
        beam(st, (sx * (ENT_X + 0.5), EAVE - 0.05, zf + 0.12), (0.0, apex + 0.05, zf + 0.12),
             1.0, 0.5, up=(0.0, 1.0, 0.0))
        beam(st, (sx * (ENT_X + 0.6), EAVE + 0.35, zf + 0.12), (0.0, apex + 0.5, zf + 0.12),
             1.15, 0.14, up=(0.0, 1.0, 0.0))
    # The roof over the portico, running back into the main roof.
    rise = PED_RISE + 0.2
    half = ENT_X + 0.6
    for sx in (-1.0, 1.0):
        pts = [(sx * half, EAVE + 0.15, zf + 0.6), (0.0, EAVE + 0.15 + rise + 0.35, zf + 0.6),
               (0.0, EAVE + 0.15 + rise + 0.35, -3.0), (sx * half, EAVE + 0.15, -3.0)]
        poly_facing(rf, pts, (sx * rise, half, 0.0), tile=2.0)
    # The gable's back, where it stands on the main roof.
    poly_facing(pl, [(-half, EAVE + 0.15, -3.0), (half, EAVE + 0.15, -3.0),
                     (0.0, EAVE + 0.15 + rise + 0.35, -3.0)], (0.0, 0.0, -1.0), tile=2.0)
    # Pedestals for the figures at the apex and the corners.
    box(st, (-0.5, apex + 0.3, zf - 0.5), (0.5, apex + 0.9, zf + 0.3))
    statues.append((around((0.0, apex + 0.9, zf - 0.1), turn), turn))
    for sx in (-1.0, 1.0):
        box(st, (sx * (ENT_X - 0.1) - 0.45, EAVE + 0.2, zf - 0.5),
            (sx * (ENT_X - 0.1) + 0.45, EAVE + 0.9, zf + 0.3))
        statues.append((around((sx * (ENT_X - 0.1), EAVE + 0.9, zf - 0.1), turn), turn))
    for name, src in tmp.items():
        for f in src.faces:
            pts = [around(src.verts[i], turn) for i in f]
            poly(m[name], pts, tile=_tile(name))


# ----- inside: the passage and the hall -------------------------------------------------------


def passage(m: dict[str, Builder]) -> None:
    """The south passage from the door to the hall: plaster walls under a barrel vault, a
    terrazzo floor, and the two leaves of the door standing open against its walls."""
    pl, tz, st, dr = m["plaster"], m["terrazzo"], m["stone"], m["doors"]
    zh = HALL_C[2] + math.sqrt(HALL_R * HALL_R - PASSAGE_HALF * PASSAGE_HALF)  # -6.656
    z0 = -WALL_T
    poly_facing(tz, [(-PASSAGE_HALF, 0.0, 0.0), (PASSAGE_HALF, 0.0, 0.0),
                     (PASSAGE_HALF, 0.0, zh - 0.3), (-PASSAGE_HALF, 0.0, zh - 0.3)],
                (0.0, 1.0, 0.0), tile=2.0)
    for sx in (-1.0, 1.0):
        x = sx * PASSAGE_HALF
        poly_facing(pl, [(x, 0.0, z0), (x, 0.0, zh), (x, PASSAGE_WALL, zh), (x, PASSAGE_WALL, z0)],
                    (-sx, 0.0, 0.0), tile=2.0)
        # A dado of stone along the foot of each wall.
        box(st, (x - 0.03 if sx > 0 else x, 0.0, zh), (x if sx > 0 else x + 0.03, 0.18, z0))
    # The vault, seen from below.
    vault = [(PASSAGE_HALF * math.cos(math.pi * i / 16), PASSAGE_WALL +
              PASSAGE_HALF * math.sin(math.pi * i / 16)) for i in range(17)]
    for i in range(16):
        (xa, ya), (xb, yb) = vault[i], vault[i + 1]
        poly_facing(pl, [(xa, ya, z0), (xb, yb, z0), (xb, yb, zh), (xa, ya, zh)],
                    (-(xa + xb), -(ya + yb - 2 * PASSAGE_WALL), 0.0), tile=2.0)
    # The inner face of the front wall round the door, and its reveal.
    for (xa, xb) in ((-PASSAGE_HALF, -DOOR_HALF), (DOOR_HALF, PASSAGE_HALF)):
        poly_facing(pl, [(xa, 0.0, z0), (xb, 0.0, z0), (xb, PASSAGE_WALL, z0),
                         (xa, PASSAGE_WALL, z0)], (0.0, 0.0, -1.0), tile=2.0)
    over = [(PASSAGE_HALF * math.cos(math.pi * i / 16),
             PASSAGE_WALL + PASSAGE_HALF * math.sin(math.pi * i / 16), z0) for i in range(17)]
    over += [(-DOOR_HALF, PASSAGE_WALL, z0), (-DOOR_HALF, DOOR_H, z0), (DOOR_HALF, DOOR_H, z0),
             (DOOR_HALF, PASSAGE_WALL, z0)]
    poly_facing(pl, over, (0.0, 0.0, -1.0), tile=2.0)
    # The lunette over the hall's opening, facing back down the passage.
    zl = HALL_C[2] + HALL_R + 0.45
    arch = [(PASSAGE_HALF * math.cos(math.pi * i / 16),
             PASSAGE_WALL + PASSAGE_HALF * math.sin(math.pi * i / 16), zl) for i in range(17)]
    poly_facing(pl, arch, (0.0, 0.0, 1.0), tile=2.0)
    poly_facing(pl, [(-PASSAGE_HALF, PASSAGE_WALL, zh), (PASSAGE_HALF, PASSAGE_WALL, zh),
                     (PASSAGE_HALF, PASSAGE_WALL, zl), (-PASSAGE_HALF, PASSAGE_WALL, zl)],
                (0.0, -1.0, 0.0), tile=2.0)
    # The door's reveal through the front wall, in stone.
    for sx in (-1.0, 1.0):
        x = sx * DOOR_HALF
        poly_facing(st, [(x, 0.0, 0.0), (x, 0.0, z0), (x, DOOR_H, z0), (x, DOOR_H, 0.0)],
                    (-sx, 0.0, 0.0), tile=1.0)
    poly_facing(st, [(-DOOR_HALF, DOOR_H, 0.0), (DOOR_HALF, DOOR_H, 0.0),
                     (DOOR_HALF, DOOR_H, z0), (-DOOR_HALF, DOOR_H, z0)], (0.0, -1.0, 0.0),
                tile=1.0)
    poly_facing(st, [(-DOOR_HALF, 0.005, 0.0), (DOOR_HALF, 0.005, 0.0),
                     (DOOR_HALF, 0.005, z0), (-DOOR_HALF, 0.005, z0)], (0.0, 1.0, 0.0), tile=1.0)
    # The two leaves, swung back against the passage walls.
    for sx in (-1.0, 1.0):
        x = sx * (PASSAGE_HALF - 0.09)
        door_leaf(dr, (x, 0.0, z0 - 0.05), (x, 0.0, z0 - 0.05 - DOOR_HALF), DOOR_H - 0.02,
                  0.08, (-sx, 0.0, 0.0))


def door_leaf(b: Builder, hinge: tuple, end: tuple, height: float, thick: float,
              facing: tuple) -> None:
    """A panelled door leaf standing on the floor from `hinge` to `end`, its face to `facing`:
    the slab and four raised panels."""
    along = sub(end, hinge)
    length = math.hypot(along[0], along[2])
    ux, uz = along[0] / length, along[2] / length
    fx, fz = facing[0], facing[2]
    beam(b, add(hinge, (0.0, 0.0, 0.0)), end, thick, height, up=(0.0, 1.0, 0.0))
    for (t0, t1, y0, y1) in ((0.12, 0.88, 0.25, 0.45 * height), (0.12, 0.88, 0.5 * height,
                                                                 height - 0.25)):
        p0 = (hinge[0] + ux * length * t0 + fx * thick * 0.5, hinge[1] + y0,
              hinge[2] + uz * length * t0 + fz * thick * 0.5)
        p1 = (hinge[0] + ux * length * t1 + fx * thick * 0.5, hinge[1] + y0,
              hinge[2] + uz * length * t1 + fz * thick * 0.5)
        beam(b, p0, p1, 0.035, y1 - y0)


def hall(m: dict[str, Builder]) -> None:
    """The round hall: painted walls with the four passages' openings and the four corner
    doors, the balcony on its cornice, the attic, and the frescoed dome with its oculus."""
    fw, pl, st, tz, dr, fd = (m["fresco_wall"], m["plaster"], m["stone"], m["terrazzo"],
                              m["doors"], m["fresco_dome"])
    c = HALL_C
    # The floor, a disc of terrazzo with a ring of stone set in it.
    lathe(tz, [(4.3, 0.0), (0.0, 0.0)], SEGMENTS, centre=c, tile=2.0, uv_mode="planar")
    lathe(tz, [(HALL_R + 0.05, 0.0), (4.6, 0.0)], SEGMENTS, centre=c, tile=2.0, uv_mode="planar")
    lathe(st, [(4.6, 0.0), (4.3, 0.0)], SEGMENTS, centre=(c[0], 0.003, c[2]), tile=1.0,
          uv_mode="planar")
    k = 3
    holes = [(-k, k, 0.0, PASSAGE_WALL)]
    for centre_k in (16, 32, 48):
        holes.append((centre_k - k, centre_k + k, 0.0, DOOR_H - 0.2))
    for centre_k in (8, 24, 40, 56):
        holes.append((centre_k - 1, centre_k + 1, 0.0, 2.8))
    # The painted wall with every opening cut in it. The south one is the passage, whose own
    # walls run through the hall's; the rest are shut, each with a stone reveal and a door at
    # the back of it.
    ring_wall_with_holes(fw, c, HALL_R, SEGMENTS, 0.0, BALCONY_Y - 0.4, holes, inward=True,
                         tile=1.0, reveal=0.5, reveal_builder=st, back_builder=dr,
                         uv_repeat=4, uv_height=BALCONY_Y - 0.2,
                         revealed=set(range(1, len(holes))))
    # Door surrounds: a stone architrave round every opening on the hall side.
    for (k0, k1, y0, y1) in holes:
        for kk in (k0, k1):
            a = math.tau * kk / SEGMENTS
            sx, sz = math.sin(a), math.cos(a)
            p = (c[0] + (HALL_R - 0.02) * sx, 0.0, c[2] + (HALL_R - 0.02) * sz)
            beam(st, p, (p[0], y1 + 0.25, p[2]), 0.28, 0.08, up=(-sx, 0.0, -sz))
        a0 = math.tau * k0 / SEGMENTS
        a1 = math.tau * k1 / SEGMENTS
        pa = (c[0] + (HALL_R - 0.02) * math.sin(a0), y1 + 0.1, c[2] + (HALL_R - 0.02) * math.cos(a0))
        pb = (c[0] + (HALL_R - 0.02) * math.sin(a1), y1 + 0.1, c[2] + (HALL_R - 0.02) * math.cos(a1))
        mid = (a0 + a1) / 2
        beam(st, pa, pb, 0.3, 0.1, up=(-math.sin(mid), 0.0, -math.cos(mid)))
    # The cornice under the balcony and the balcony itself.
    lathe(st, [(HALL_R, BALCONY_Y - 0.4), (HALL_R - 0.08, BALCONY_Y - 0.36),
               (HALL_R - 0.14, BALCONY_Y - 0.22), (HALL_R - 0.5, BALCONY_Y - 0.12),
               (HALL_R - 0.9, BALCONY_Y - 0.05), (HALL_R - 0.9, BALCONY_Y),
               (HALL_R + 0.05, BALCONY_Y)], SEGMENTS, centre=c, flip=True,
          sharp={1, 2, 3, 4, 5}, tile=1.0)
    inner = HALL_R - 0.9
    rail_r = inner + 0.12
    # The balusters: vase-turned, round the whole ring.
    count = 88
    baluster = [(0.0, 0.0), (0.075, 0.0), (0.075, 0.06), (0.05, 0.08), (0.055, 0.14),
                (0.085, 0.28), (0.09, 0.36), (0.07, 0.46), (0.04, 0.56), (0.035, 0.62),
                (0.06, 0.66), (0.075, 0.7), (0.075, 0.76), (0.0, 0.76)]
    for i in range(count):
        a = math.tau * (i + 0.5) / count
        p = (c[0] + rail_r * math.sin(a), BALCONY_Y + 0.08, c[2] + rail_r * math.cos(a))
        lathe(st, baluster, 10, centre=p, sharp={1, 2, 11, 12}, tile=1.0)
    lathe(st, [(rail_r + 0.12, BALCONY_Y), (rail_r + 0.12, BALCONY_Y + 0.08),
               (rail_r - 0.12, BALCONY_Y + 0.08), (rail_r - 0.12, BALCONY_Y)], SEGMENTS,
          centre=c, sharp={1, 2}, tile=1.0)
    lathe(st, [(rail_r + 0.14, BALCONY_Y + 0.84), (rail_r + 0.14, BALCONY_Y + 0.96),
               (rail_r - 0.14, BALCONY_Y + 0.96), (rail_r - 0.14, BALCONY_Y + 0.84),
               (rail_r + 0.14, BALCONY_Y + 0.84)], SEGMENTS, centre=c, sharp={1, 2, 3}, tile=1.0)
    # The attic over the balcony, with the dome springing from its cornice.
    lathe(pl, [(HALL_R, BALCONY_Y), (HALL_R, DOME_SPRING - 0.3)], SEGMENTS, centre=c, flip=True,
          tile=2.0, uv_mode="height")
    lathe(st, [(HALL_R, DOME_SPRING - 0.3), (HALL_R - 0.15, DOME_SPRING - 0.2),
               (HALL_R - 0.2, DOME_SPRING), (HALL_R, DOME_SPRING)], SEGMENTS, centre=c,
          flip=True, sharp={1, 2}, tile=1.0)
    dome = []
    top = math.asin(OCULUS_R / HALL_R)
    for i in range(25):
        a = (math.pi / 2 - top) * i / 24
        dome.append((HALL_R * math.cos(a), DOME_SPRING + HALL_R * math.sin(a)))
    _dome_lathe(fd, dome, c)
    oy = dome[-1][1]
    lathe(pl, [(OCULUS_R, oy), (OCULUS_R, oy + 1.2)], 32, centre=c, flip=True, tile=1.0)
    lathe(m["oculus"], [(OCULUS_R, oy + 1.2), (0.0, oy + 1.2)], 32, centre=c, flip=True,
          tile=1.0)


def _dome_lathe(b: Builder, profile: list, centre) -> None:
    """The dome's inside, with UVs that lay the painted eighth eight times round, the oculus
    at the top of the image and the springing at the bottom."""
    segs = SEGMENTS
    rings = []
    for (r, y) in profile:
        ring = []
        for k in range(segs + 1):
            a = math.tau * k / segs
            ring.append(b.vert((centre[0] + r * math.sin(a), y, centre[2] + r * math.cos(a))))
        rings.append(ring)
    n = len(profile)
    for i in range(n - 1):
        for k in range(segs):
            v0 = 1.0 - i / (n - 1)
            v1 = 1.0 - (i + 1) / (n - 1)
            u0 = k / segs * 8
            u1 = (k + 1) / segs * 8
            idx = [rings[i][k], rings[i + 1][k], rings[i + 1][k + 1], rings[i][k + 1]]
            b.face(idx, [(u0, v0), (u0, v1), (u1, v1), (u1, v0)])


# ----- the garden -----------------------------------------------------------------------------


def garden(m: dict[str, Builder], trees: list) -> None:
    """The terrace the villa stands on: paved for thirty metres round it, a low wall at its
    edge open on the four axes, gravel walks out from the openings between rows of cypress,
    and lawn beyond."""
    c = HALL_C
    pv, st, gr, lw = m["paving"], m["stone"], m["gravel"], m["lawn"]
    t = 30.0
    poly_facing(pv, [(c[0] - t, GROUND, c[2] - t), (c[0] + t, GROUND, c[2] - t),
                     (c[0] + t, GROUND, c[2] + t), (c[0] - t, GROUND, c[2] + t)],
                (0.0, 1.0, 0.0), tile=3.6)
    big = 220.0
    poly_facing(lw, [(c[0] - big, GROUND - 0.03, c[2] - big), (c[0] + big, GROUND - 0.03, c[2] - big),
                     (c[0] + big, GROUND - 0.03, c[2] + big), (c[0] - big, GROUND - 0.03, c[2] + big)],
                (0.0, 1.0, 0.0), tile=2.0)
    gap = 4.0
    for turn in (0.0, 90.0, 180.0, 270.0):
        tmp = builders()
        # The wall along this side, either side of the opening.
        for (x0, x1) in ((-t, -gap), (gap, t)):
            box(tmp["stone"], (x0, GROUND, -BLOCK_HALF + t - 0.25),
                (x1, GROUND + 0.75, -BLOCK_HALF + t + 0.25))
            box(tmp["stone"], (x0 - 0.05, GROUND + 0.75, -BLOCK_HALF + t - 0.32),
                (x1 + 0.05, GROUND + 0.86, -BLOCK_HALF + t + 0.32))
        for x0 in (-gap - 0.6, gap):
            box(tmp["stone"], (x0, GROUND, -BLOCK_HALF + t - 0.35),
                (x0 + 0.6, GROUND + 1.3, -BLOCK_HALF + t + 0.35))
        # The walk.
        z_in = -BLOCK_HALF + t
        z_out = -BLOCK_HALF + t + 90.0
        poly_facing(tmp["gravel"], [(-3.0, GROUND - 0.015, z_in), (3.0, GROUND - 0.015, z_in),
                                    (3.0, GROUND - 0.015, z_out), (-3.0, GROUND - 0.015, z_out)],
                    (0.0, 1.0, 0.0), tile=1.0)
        for i in range(9):
            for sx in (-1.0, 1.0):
                z = z_in + 6.0 + i * 9.0
                trees.append((around((sx * 5.5, GROUND, z), turn),
                              0.85 + 0.3 * ((i * 7 + int(sx + 1) * 3 + int(turn)) % 5) / 4.0))
        for name, src in tmp.items():
            for f in src.faces:
                pts = [around(src.verts[i], turn) for i in f]
                poly(m[name], pts, tile=_tile(name))


def build() -> tuple[dict[str, Builder], list, list, list]:
    m = builders()
    columns: list = []
    statues: list = []
    trees: list = []
    block(m)
    for turn in (0.0, 90.0, 180.0, 270.0):
        portico(m, turn, columns, statues)
    passage(m)
    hall(m)
    garden(m, trees)
    return m, columns, statues, trees
