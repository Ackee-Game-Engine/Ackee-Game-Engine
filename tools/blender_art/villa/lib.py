"""Geometry for the villa: a small mesh builder in the engine's own coordinates, and the
Blender side of turning what it builds into an object and a glTF.

Everything here is arithmetic on lists. Nothing reads the clock, the environment or an
unseeded random source, and nothing depends on Blender's operator context beyond the export
itself, so a build is the same bytes every time on the pinned Blender (see README.md).

Coordinates are the engine's: metres, +Y up, the south portico facing +Z. Blender is Z-up, so
`to_blender` turns (x, y, z) into (x, -z, y) when the object is made, and the glTF exporter's
+Y-up conversion turns it back. Faces are wound counter-clockwise seen from the front.

Shading is decided by sharing: every face is marked smooth, and a crease is a place where two
faces do not share vertices. A box's faces each own their corners, so a box is flat-shaded; a
column's shaft shares its rings, so it is round.
"""

from __future__ import annotations

import math
from dataclasses import dataclass, field

Vec = tuple[float, float, float]

# The Vicentine foot, in metres. Palladio's plates are dimensioned in it.
VF = 0.357


# ----- vectors ----------------------------------------------------------------------------------


def add(a: Vec, b: Vec) -> Vec:
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def sub(a: Vec, b: Vec) -> Vec:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def mul(a: Vec, s: float) -> Vec:
    return (a[0] * s, a[1] * s, a[2] * s)


def dot(a: Vec, b: Vec) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def cross(a: Vec, b: Vec) -> Vec:
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def norm(a: Vec) -> Vec:
    length = math.sqrt(dot(a, a))
    return (a[0] / length, a[1] / length, a[2] / length) if length > 1e-12 else (0.0, 1.0, 0.0)


def lerp(a: Vec, b: Vec, t: float) -> Vec:
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t)


def rot_y(p: Vec, degrees: float) -> Vec:
    """Turns a point about the vertical axis, the engine's way: positive is anticlockwise
    seen from above."""
    a = math.radians(degrees)
    c, s = math.cos(a), math.sin(a)
    return (p[0] * c + p[2] * s, p[1], -p[0] * s + p[2] * c)


def hash01(*values: int) -> float:
    """A deterministic hash to [0, 1): the sample's only source of variety besides seeded
    generators."""
    h = 2166136261
    for v in values:
        h ^= v & 0xFFFFFFFF
        h = (h * 16777619) & 0xFFFFFFFF
        h ^= h >> 13
        h = (h * 0x5BD1E995) & 0xFFFFFFFF
        h ^= h >> 15
    return h / 4294967296.0


# ----- the builder ------------------------------------------------------------------------------


@dataclass
class Builder:
    """Vertices, faces and per-corner UVs, in engine coordinates."""

    name: str
    verts: list[Vec] = field(default_factory=list)
    faces: list[tuple[int, ...]] = field(default_factory=list)
    uvs: list[tuple[tuple[float, float], ...]] = field(default_factory=list)
    mats: list[int] = field(default_factory=list)
    material: int = 0

    def vert(self, p: Vec) -> int:
        self.verts.append((float(p[0]), float(p[1]), float(p[2])))
        return len(self.verts) - 1

    def face(self, idx: list[int], uv: list[tuple[float, float]]) -> None:
        if len(idx) < 3:
            return
        self.faces.append(tuple(idx))
        self.uvs.append(tuple(uv))
        self.mats.append(self.material)

    def triangles(self) -> int:
        return sum(len(f) - 2 for f in self.faces)

    def extend(self, other: "Builder") -> None:
        base = len(self.verts)
        self.verts.extend(other.verts)
        for f, uv, m in zip(other.faces, other.uvs, other.mats):
            self.faces.append(tuple(i + base for i in f))
            self.uvs.append(uv)
            self.mats.append(m)

    def transformed(self, fn) -> "Builder":
        out = Builder(self.name, [fn(v) for v in self.verts], list(self.faces), list(self.uvs),
                      list(self.mats), self.material)
        return out


def planar_uv(p: Vec, n: Vec, tile: float) -> tuple[float, float]:
    """World-space UVs in metres over `tile`: floors take X and Z, walls take the horizontal
    along the face and the height, with up the wall towards the top of the image."""
    if abs(n[1]) > 0.7:
        return (p[0] / tile, p[2] / tile)
    t = norm((-n[2], 0.0, n[0]))
    return (dot(p, t) / tile, -p[1] / tile)


def poly(b: Builder, pts: list[Vec], tile: float = 1.0, uvs=None) -> None:
    """A flat polygon with its own vertices, wound as given."""
    n = norm(cross(sub(pts[1], pts[0]), sub(pts[-1], pts[0])))
    if len(pts) > 3:
        # The normal of a fan, in case the first corner is degenerate.
        acc = (0.0, 0.0, 0.0)
        for i in range(1, len(pts) - 1):
            acc = add(acc, cross(sub(pts[i], pts[0]), sub(pts[i + 1], pts[0])))
        n = norm(acc)
    idx = [b.vert(p) for p in pts]
    uv = uvs if uvs is not None else [planar_uv(p, n, tile) for p in pts]
    b.face(idx, uv)


def poly_facing(b: Builder, pts: list[Vec], want: Vec, tile: float = 1.0) -> None:
    """A flat polygon turned to face `want`, whichever way its corners were listed."""
    acc = (0.0, 0.0, 0.0)
    for i in range(1, len(pts) - 1):
        acc = add(acc, cross(sub(pts[i], pts[0]), sub(pts[i + 1], pts[0])))
    if dot(acc, want) < 0.0:
        pts = list(reversed(pts))
    poly(b, pts, tile)


def quad(b: Builder, a: Vec, c: Vec, d: Vec, e: Vec, tile: float = 1.0) -> None:
    poly(b, [a, c, d, e], tile)


def box(b: Builder, lo: Vec, hi: Vec, tile: float = 1.0, skip: str = "") -> None:
    """An axis-aligned box. `skip` names faces to leave out: any of "xXyYzZ" (lower case the
    minimum side)."""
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
        if key not in skip:
            poly(b, pts, tile)


def oriented_box(b: Builder, centre: Vec, half: Vec, yaw: float, tile: float = 1.0) -> None:
    """A box turned about the vertical by `yaw` degrees."""
    tmp = Builder("tmp")
    box(tmp, (-half[0], -half[1], -half[2]), half, tile)
    for f, uv in zip(tmp.faces, tmp.uvs):
        pts = [add(rot_y(tmp.verts[i], yaw), centre) for i in f]
        poly(b, pts, tile)


def lathe(b: Builder, profile: list[tuple[float, float]], segments: int, centre: Vec = (0, 0, 0),
          sharp: set[int] | None = None, a0: float = 0.0, a1: float = 360.0,
          tile: float = 1.0, cap_ends: bool = False, flip: bool = False,
          axis: str = "y", uv_mode: str = "arc") -> None:
    """Revolves a profile of (radius, height) points about a vertical axis through `centre`.

    Profile points listed in `sharp` are creases: the faces either side of one do not share
    its ring. The profile is walked bottom to top on the outside, so faces point outward;
    `flip` turns them in (a dome seen from below, a hall seen from inside).

    `axis` "x" or "z" lays the axis horizontally (a volute's bolster), with "height" along
    that axis.
    """
    sharp = sharp or set()
    if axis == "x":
        # Laid along X the revolution runs the other way round, so the faces would point in.
        flip = not flip
    full = abs((a1 - a0) - 360.0) < 1e-6
    ring_count = segments if full else segments + 1

    def place(r: float, h: float, ang: float) -> Vec:
        c, s = math.cos(ang), math.sin(ang)
        if axis == "y":
            return (centre[0] + r * c, centre[1] + h, centre[2] - r * s)
        if axis == "x":
            return (centre[0] + h, centre[1] + r * c, centre[2] - r * s)
        return (centre[0] + r * c, centre[1] + r * s, centre[2] + h)

    # Arc length down the profile, for the V coordinate.
    lengths = [0.0]
    for i in range(1, len(profile)):
        dr = profile[i][0] - profile[i - 1][0]
        dh = profile[i][1] - profile[i - 1][1]
        lengths.append(lengths[-1] + math.hypot(dr, dh))
    rmax = max(p[0] for p in profile) or 1.0

    # Rings: each profile point gets one ring, or two at a crease (one for the segment below
    # and one for the segment above).
    rings_below: list[list[int]] = []
    rings_above: list[list[int]] = []
    for i, (r, h) in enumerate(profile):
        ring = []
        for k in range(ring_count):
            t = k / segments
            ang = math.radians(a0 + (a1 - a0) * t)
            ring.append(b.vert(place(r, h, ang)))
        rings_below.append(ring)
        if i in sharp:
            ring2 = [b.vert(b.verts[v]) for v in ring]
            rings_above.append(ring2)
        else:
            rings_above.append(ring)

    def uv(i: int, k: int) -> tuple[float, float]:
        t = k / segments
        u = (a1 - a0) * t / 360.0 * math.tau * rmax / tile
        if uv_mode == "planar":
            # Flat rings and discs: world X and Z, as a floor's.
            p = b.verts[rings_below[i][k % ring_count]]
            return (p[0] / tile, p[2] / tile)
        if uv_mode == "height":
            v = -profile[i][1] / tile
        else:
            v = -lengths[i] / tile
        return (u, v)

    for i in range(len(profile) - 1):
        lo = rings_above[i]
        hi = rings_below[i + 1]
        for k in range(segments):
            k1 = (k + 1) % ring_count if full else k + 1
            quad_idx = [lo[k], lo[k1], hi[k1], hi[k]]
            quad_uv = [uv(i, k), uv(i, k + 1), uv(i + 1, k + 1), uv(i + 1, k)]
            # Degenerate quads at the pole become triangles.
            if profile[i][0] < 1e-6:
                quad_idx = [lo[k], hi[k1], hi[k]]
                quad_uv = [uv(i, k), uv(i + 1, k + 1), uv(i + 1, k)]
            elif profile[i + 1][0] < 1e-6:
                quad_idx = [lo[k], lo[k1], hi[k]]
                quad_uv = [uv(i, k), uv(i, k + 1), uv(i + 1, k)]
            if flip:
                quad_idx = list(reversed(quad_idx))
                quad_uv = list(reversed(quad_uv))
            b.face(quad_idx, quad_uv)
    if cap_ends and not full:
        for k in (0, segments):
            ang = math.radians(a0 + (a1 - a0) * k / segments)
            pts = [place(r, h, ang) for (r, h) in profile]
            if k == 0:
                pts = list(reversed(pts))
            if flip:
                pts = list(reversed(pts))
            poly(b, pts, tile)


def sweep(b: Builder, profile: list[tuple[float, float]], path: list[tuple[float, float]],
          y: float, closed: bool, sharp: set[int] | None = None, tile: float = 1.0,
          caps: bool = True) -> None:
    """Runs a moulding's profile along a path in the horizontal plane at height `y`.

    The profile is (out, up) pairs: `out` measured outward from the path to its right as it
    is walked, `up` from `y`. Walk a closed path anticlockwise seen from above with the
    outside on the right... which for an anticlockwise loop is the outside. Corners are
    mitred."""
    sharp = sharp or set()
    n = len(path)
    dirs = []
    count = n if closed else n - 1
    for i in range(count):
        p0 = path[i]
        p1 = path[(i + 1) % n]
        d = (p1[0] - p0[0], p1[1] - p0[1])
        length = math.hypot(*d)
        dirs.append((d[0] / length, d[1] / length))

    def outward(d):
        # Outward of a loop walked anticlockwise seen from above (+X, then -Z): walking +X
        # along the south side, outward is +Z.
        return (-d[1], d[0])

    frames = []
    for i in range(n):
        if closed:
            d_in = dirs[(i - 1) % n]
            d_out = dirs[i % n]
        else:
            d_in = dirs[max(i - 1, 0)]
            d_out = dirs[min(i, count - 1)]
        o_in = outward(d_in)
        o_out = outward(d_out)
        m = (o_in[0] + o_out[0], o_in[1] + o_out[1])
        ml = math.hypot(*m)
        m = (m[0] / ml, m[1] / ml)
        scale = 1.0 / max(m[0] * o_out[0] + m[1] * o_out[1], 0.2)
        frames.append((path[i], (m[0] * scale, m[1] * scale)))

    lengths = [0.0]
    for i in range(1, len(profile)):
        lengths.append(lengths[-1] + math.hypot(profile[i][0] - profile[i - 1][0],
                                                profile[i][1] - profile[i - 1][1]))

    # Each path segment gets its own vertices, so the corners are creases.
    run = 0.0
    for s in range(count):
        a = frames[s]
        c = frames[(s + 1) % n]
        seg_len = math.hypot(c[0][0] - a[0][0], c[0][1] - a[0][1])
        for i in range(len(profile) - 1):
            p_lo, p_hi = profile[i], profile[i + 1]
            pts = [
                (a[0][0] + a[1][0] * p_lo[0], y + p_lo[1], a[0][1] + a[1][1] * p_lo[0]),
                (c[0][0] + c[1][0] * p_lo[0], y + p_lo[1], c[0][1] + c[1][1] * p_lo[0]),
                (c[0][0] + c[1][0] * p_hi[0], y + p_hi[1], c[0][1] + c[1][1] * p_hi[0]),
                (a[0][0] + a[1][0] * p_hi[0], y + p_hi[1], a[0][1] + a[1][1] * p_hi[0]),
            ]
            uvs = [(run / tile, -lengths[i] / tile), ((run + seg_len) / tile, -lengths[i] / tile),
                   ((run + seg_len) / tile, -lengths[i + 1] / tile),
                   (run / tile, -lengths[i + 1] / tile)]
            poly(b, pts, tile, uvs)
        run += seg_len
    if caps and not closed:
        for end, idx in ((0, 0), (1, n - 1)):
            f = frames[idx]
            pts = [(f[0][0] + f[1][0] * p[0], y + p[1], f[0][1] + f[1][1] * p[0]) for p in profile]
            # Close the profile back along its inner edge.
            pts.append((f[0][0], y + profile[-1][1], f[0][1]))
            pts.append((f[0][0], y + profile[0][1], f[0][1]))
            if end == 0:
                pts = list(reversed(pts))
            poly(b, pts, tile)


def wall_with_holes(b: Builder, origin: Vec, along: Vec, length: float, y0: float, y1: float,
                    holes: list[tuple[float, float, float, float]], tile: float = 1.0,
                    reveal: float = 0.0, reveal_builder: Builder | None = None,
                    back_builder: Builder | None = None,
                    revealed: set[int] | None = None) -> None:
    """A flat wall face from `origin` along the horizontal unit vector `along` for `length`,
    from `y0` to `y1`, facing to the right of `along` (the outward side when a building is
    walked anticlockwise from above), with rectangular holes (u0, u1, v0, v1) in metres
    along the wall and up it.

    The face is cut into a grid at every hole edge and the cells inside a hole are left out.
    With a `reveal`, each hole gets its four jambs that deep into the wall, and a back panel
    at the bottom of it in `back_builder` (shutters, a door leaf, the dark of a room)."""
    us = sorted({0.0, length, *[h[0] for h in holes], *[h[1] for h in holes]})
    vs = sorted({y0, y1, *[h[2] for h in holes], *[h[3] for h in holes]})
    normal = (-along[2], 0.0, along[0])

    def at(u: float, v: float, depth: float = 0.0) -> Vec:
        return (origin[0] + along[0] * u - normal[0] * depth, v,
                origin[2] + along[2] * u - normal[2] * depth)

    def inside(u: float, v: float) -> bool:
        return any(h[0] < u < h[1] and h[2] < v < h[3] for h in holes)

    for i in range(len(us) - 1):
        for j in range(len(vs) - 1):
            uc = 0.5 * (us[i] + us[i + 1])
            vc = 0.5 * (vs[j] + vs[j + 1])
            if inside(uc, vc):
                continue
            pts = [at(us[i], vs[j]), at(us[i + 1], vs[j]), at(us[i + 1], vs[j + 1]),
                   at(us[i], vs[j + 1])]
            poly(b, pts, tile)
    if reveal > 0.0:
        rb = reveal_builder or b
        for index, (u0, u1, v0, v1) in enumerate(holes):
            if revealed is not None and index not in revealed:
                continue
            # Jambs and head and sill, facing into the opening.
            poly_facing(rb, [at(u0, v0, reveal), at(u0, v0), at(u0, v1), at(u0, v1, reveal)],
                        along, tile)
            poly_facing(rb, [at(u1, v0), at(u1, v0, reveal), at(u1, v1, reveal), at(u1, v1)],
                        mul(along, -1.0), tile)
            poly_facing(rb, [at(u0, v1), at(u1, v1), at(u1, v1, reveal), at(u0, v1, reveal)],
                        (0.0, -1.0, 0.0), tile)
            if v0 > y0 + 1e-6:
                poly_facing(rb, [at(u0, v0, reveal), at(u1, v0, reveal), at(u1, v0),
                                 at(u0, v0)], (0.0, 1.0, 0.0), tile)
            if back_builder is not None:
                poly_facing(back_builder, [at(u0, v0, reveal), at(u1, v0, reveal),
                                           at(u1, v1, reveal), at(u0, v1, reveal)], normal, tile)


def ring_wall_with_holes(b: Builder, centre: Vec, radius: float, segments: int, y0: float,
                         y1: float, holes: list[tuple[int, int, float, float]], inward: bool,
                         tile: float = 1.0, reveal: float = 0.0,
                         reveal_builder: Builder | None = None,
                         back_builder: Builder | None = None,
                         uv_repeat: int = 1, uv_height: float | None = None,
                         revealed: set[int] | None = None) -> None:
    """A cylindrical wall of `segments` facets with holes given as (first segment, last
    segment exclusive, bottom, top). Seen from inside when `inward`.

    The UVs wrap the image `uv_repeat` times round, and run from the top of the image at
    `y1` to the bottom at `y0` (or over `uv_height` metres), which is how the hall's painted
    walls are laid on."""
    vs_all = sorted({y0, y1, *[h[2] for h in holes], *[h[3] for h in holes]})
    span = uv_height if uv_height is not None else (y1 - y0)

    def at(k: float, v: float, r: float = radius) -> Vec:
        ang = math.tau * k / segments
        return (centre[0] + r * math.sin(ang), v, centre[2] + r * math.cos(ang))

    def in_hole(k: int, v: float) -> tuple[int, int, float, float] | None:
        # A hole may start at a negative segment, to straddle segment 0.
        for h in holes:
            if (k - h[0]) % segments < (h[1] - h[0]) and h[2] < v < h[3]:
                return h
        return None

    # Shared vertices round each band, so the wall is smooth round and creased at the bands.
    for j in range(len(vs_all) - 1):
        va, vb = vs_all[j], vs_all[j + 1]
        vc = 0.5 * (va + vb)
        ring_lo = [b.vert(at(k, va)) for k in range(segments + 1)]
        ring_hi = [b.vert(at(k, vb)) for k in range(segments + 1)]
        for k in range(segments):
            if in_hole(k, vc):
                continue
            uv_u0 = k / segments * uv_repeat
            uv_u1 = (k + 1) / segments * uv_repeat
            idx = [ring_lo[k], ring_lo[k + 1], ring_hi[k + 1], ring_hi[k]]
            uv = [(uv_u0, (y1 - va) / span), (uv_u1, (y1 - va) / span),
                  (uv_u1, (y1 - vb) / span), (uv_u0, (y1 - vb) / span)]
            # Walking k forward goes anticlockwise seen from above (towards +X from +Z), so
            # these quads face out; the inside is the other way round.
            if inward:
                idx = list(reversed(idx))
                uv = list(reversed(uv))
            b.face(idx, uv)
    if reveal > 0.0:
        rb = reveal_builder or b
        depth = reveal if not inward else -reveal
        for index, (k0, k1, v0, v1) in enumerate(holes):
            if revealed is not None and index not in revealed:
                continue
            r_in = radius
            r_out = radius - depth
            mid = 0.5 * (k0 + k1)
            for k in (k0, k1):
                pts = [at(k, v0, r_out), at(k, v0, r_in), at(k, v1, r_in), at(k, v1, r_out)]
                # A jamb faces the middle of its opening.
                towards = sub(at(mid, v0, r_in), at(k, v0, r_in))
                poly_facing(rb, pts, towards, tile)
            for k in range(k0, k1):
                pts = [at(k, v1, r_in), at(k + 1, v1, r_in), at(k + 1, v1, r_out),
                       at(k, v1, r_out)]
                poly_facing(rb, pts, (0.0, -1.0, 0.0), tile)
            if back_builder is not None:
                for k in range(k0, k1):
                    pts = [at(k, v0, r_out), at(k + 1, v0, r_out), at(k + 1, v1, r_out),
                           at(k, v1, r_out)]
                    ang = math.tau * (k + 0.5) / segments
                    radial = (math.sin(ang), 0.0, math.cos(ang))
                    poly_facing(back_builder, pts, radial if not inward else mul(radial, -1.0),
                                tile)


def tube(b: Builder, path: list[Vec], radius: float | list[float], sides: int,
         closed: bool = False, tile: float = 1.0) -> None:
    """A round tube along a 3D polyline, smooth all round, for rings, rods and scrolls."""
    n = len(path)
    radii = radius if isinstance(radius, list) else [radius] * n
    rings = []
    prev_side = None
    for i in range(n):
        if closed:
            t = norm(sub(path[(i + 1) % n], path[(i - 1) % n]))
        else:
            t = norm(sub(path[min(i + 1, n - 1)], path[max(i - 1, 0)]))
        if prev_side is None:
            ref = (0.0, 1.0, 0.0) if abs(t[1]) < 0.9 else (1.0, 0.0, 0.0)
            side = norm(cross(t, ref))
        else:
            # Parallel transport, so the tube does not twist.
            side = norm(sub(prev_side, mul(t, dot(prev_side, t))))
        prev_side = side
        up = cross(side, t)
        ring = []
        for k in range(sides):
            a = math.tau * k / sides
            off = add(mul(side, math.cos(a) * radii[i]), mul(up, math.sin(a) * radii[i]))
            ring.append(b.vert(add(path[i], off)))
        rings.append(ring)
    segs = n if closed else n - 1
    for i in range(segs):
        r0 = rings[i]
        r1 = rings[(i + 1) % n]
        for k in range(sides):
            k1 = (k + 1) % sides
            b.face([r0[k], r1[k], r1[k1], r0[k1]],
                   [(i / tile, k / sides), ((i + 1) / tile, k / sides),
                    ((i + 1) / tile, (k + 1) / sides), (i / tile, (k + 1) / sides)])
    if not closed:
        for end, ring in ((0, rings[0]), (1, rings[-1])):
            centre = b.vert(path[0] if end == 0 else path[-1])
            for k in range(sides):
                k1 = (k + 1) % sides
                if end == 0:
                    b.face([centre, ring[k1], ring[k]], [(0.5, 0.5)] * 3)
                else:
                    b.face([centre, ring[k], ring[k1]], [(0.5, 0.5)] * 3)


def beam(b: Builder, p0: Vec, p1: Vec, width: float, height: float, up: Vec = (0.0, 1.0, 0.0),
         tile: float = 1.0) -> None:
    """A rectangular beam from `p0` to `p1`: `width` across, `height` along `up` (made square
    to the beam), centred on the line across and standing on it."""
    t = norm(sub(p1, p0))
    side = norm(cross(t, up))
    u = norm(cross(side, t))
    hw = width * 0.5
    corners = []
    for p in (p0, p1):
        corners.append([add(add(p, mul(side, -hw)), (0.0, 0.0, 0.0)),
                        add(p, mul(side, hw)),
                        add(add(p, mul(side, hw)), mul(u, height)),
                        add(add(p, mul(side, -hw)), mul(u, height))])
    a, c = corners
    centre = add(lerp(p0, p1, 0.5), mul(u, height * 0.5))
    faces = [[a[0], a[1], c[1], c[0]], [a[1], a[2], c[2], c[1]], [a[2], a[3], c[3], c[2]],
             [a[3], a[0], c[0], c[3]], [a[0], a[1], a[2], a[3]], [c[0], c[1], c[2], c[3]]]
    for f in faces:
        mid = mul(add(add(f[0], f[1]), add(f[2], f[3])), 0.25)
        poly_facing(b, f, sub(mid, centre), tile)


def gable(b: Builder, x0: float, x1: float, y: float, rise: float, z_front: float,
          z_back: float, overhang: float, tile: float = 1.0) -> None:
    """A pitched roof over the span x0..x1, ridge along Z, from `z_front` back to `z_back`."""
    xm = 0.5 * (x0 + x1)
    ridge = y + rise
    poly_facing(b, [(x0 - overhang, y - overhang * rise / (xm - x0), z_front),
                    (xm, ridge, z_front), (xm, ridge, z_back),
                    (x0 - overhang, y - overhang * rise / (xm - x0), z_back)],
                (-rise, xm - x0, 0.0), tile)
    poly_facing(b, [(xm, ridge, z_front), (x1 + overhang, y - overhang * rise / (x1 - xm), z_front),
                    (x1 + overhang, y - overhang * rise / (x1 - xm), z_back), (xm, ridge, z_back)],
                (rise, x1 - xm, 0.0), tile)


# ----- Blender ----------------------------------------------------------------------------------


def to_blender(p: Vec) -> Vec:
    return (p[0], -p[2], p[1])


def make_object(builder: Builder, materials: list[tuple[str, tuple[float, float, float, float],
                                                        float, float]]):
    """Turns a builder into a Blender mesh object with the given material slots, each a
    (name, base colour, roughness, metallic). Returns the object, linked to the scene."""
    import bpy

    mesh = bpy.data.meshes.new(builder.name)
    mesh.from_pydata([to_blender(v) for v in builder.verts], [], [list(f) for f in builder.faces])
    mesh.validate(clean_customdata=False)
    uv_layer = mesh.uv_layers.new(name="UVMap")
    loop_uvs = []
    for f_uv in builder.uvs:
        for uv in f_uv:
            # glTF's V runs down the image and Blender's up it; the exporter flips it, so
            # this flip makes the engine see exactly the numbers the builder wrote.
            loop_uvs.extend((uv[0], 1.0 - uv[1]))
    uv_layer.data.foreach_set("uv", loop_uvs)
    mesh.polygons.foreach_set("material_index", builder.mats)
    mesh.polygons.foreach_set("use_smooth", [True] * len(builder.faces))
    mesh.update()
    for (name, colour, roughness, metallic) in materials:
        mat = bpy.data.materials.get(name)
        if mat is None:
            mat = bpy.data.materials.new(name)
            mat.use_nodes = True
            bsdf = mat.node_tree.nodes.get("Principled BSDF")
            bsdf.inputs["Base Color"].default_value = colour
            bsdf.inputs["Roughness"].default_value = roughness
            bsdf.inputs["Metallic"].default_value = metallic
        mesh.materials.append(mat)
    obj = bpy.data.objects.new(builder.name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def clear_scene() -> None:
    import bpy

    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    for mesh in list(bpy.data.meshes):
        bpy.data.meshes.remove(mesh)
    for mat in list(bpy.data.materials):
        bpy.data.materials.remove(mat)


def export_glb(obj, path: str, copyright_line: str) -> None:
    """Writes one object as a binary glTF: no cameras, lights, animation or images (the
    villa's textures are named by its material files, so the models carry factors only)."""
    import bpy

    bpy.ops.object.select_all(action="DESELECT")
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_apply=True,
        export_texcoords=True,
        export_normals=True,
        export_tangents=False,
        export_materials="EXPORT",
        export_image_format="NONE",
        export_animations=False,
        export_cameras=False,
        export_lights=False,
        export_extras=False,
        export_copyright=copyright_line,
        export_draco_mesh_compression_enable=False,
        will_save_settings=False,
    )


def apply_modifiers(obj) -> None:
    """Bakes an object's modifier stack into its mesh."""
    import bpy

    bpy.ops.object.select_all(action="DESELECT")
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    for mod in list(obj.modifiers):
        bpy.ops.object.modifier_apply(modifier=mod.name)
