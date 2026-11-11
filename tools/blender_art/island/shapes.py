"""Shapes the island needs that the villa's builder does not have: noise in three dimensions, an
icosphere, and rocks sculpted from one.

A rock is an icosphere stretched to its proportions, pushed in and out along its normals by
fractal noise, and chiselled: a handful of planes cut it, every vertex beyond a plane being moved
back onto it, which leaves the flat fractured faces real stone breaks into. Strata (for the cliffs)
are a ripple in the height. Every number comes from `lib.hash01` and a seed, so a rock is the
same mesh every build.

UVs are a box projection: each face takes the two axes across its normal's largest component,
in metres over the texture's repeat. The vertices are shared, so the stone shades smooth, and only
the UVs part at the projection's seams.
"""

from __future__ import annotations

import math

import lib

Vec = lib.Vec


# ----- noise ------------------------------------------------------------------------------------


def _lattice(seed: int, x: int, y: int, z: int) -> float:
    return lib.hash01(seed, x, y, z)


def noise3(seed: int, p: Vec) -> float:
    """Value noise in [0, 1], smoothly interpolated between integer lattice points."""
    x0, y0, z0 = math.floor(p[0]), math.floor(p[1]), math.floor(p[2])
    fx, fy, fz = p[0] - x0, p[1] - y0, p[2] - z0
    sx = fx * fx * (3 - 2 * fx)
    sy = fy * fy * (3 - 2 * fy)
    sz = fz * fz * (3 - 2 * fz)

    def c(dx: int, dy: int, dz: int) -> float:
        return _lattice(seed, x0 + dx, y0 + dy, z0 + dz)

    x00 = c(0, 0, 0) + (c(1, 0, 0) - c(0, 0, 0)) * sx
    x10 = c(0, 1, 0) + (c(1, 1, 0) - c(0, 1, 0)) * sx
    x01 = c(0, 0, 1) + (c(1, 0, 1) - c(0, 0, 1)) * sx
    x11 = c(0, 1, 1) + (c(1, 1, 1) - c(0, 1, 1)) * sx
    y0v = x00 + (x10 - x00) * sy
    y1v = x01 + (x11 - x01) * sy
    return y0v + (y1v - y0v) * sz


def fbm3(seed: int, p: Vec, octaves: int) -> float:
    total = norm = 0.0
    amp, freq = 1.0, 1.0
    for o in range(octaves):
        total += amp * noise3(seed + o * 101, (p[0] * freq, p[1] * freq, p[2] * freq))
        norm += amp
        amp *= 0.5
        freq *= 2.0
    return total / norm


# ----- an icosphere -----------------------------------------------------------------------------


def icosphere(subdivisions: int) -> tuple[list[Vec], list[tuple[int, int, int]]]:
    t = (1.0 + math.sqrt(5.0)) / 2.0
    verts = [lib.norm(v) for v in [
        (-1, t, 0), (1, t, 0), (-1, -t, 0), (1, -t, 0),
        (0, -1, t), (0, 1, t), (0, -1, -t), (0, 1, -t),
        (t, 0, -1), (t, 0, 1), (-t, 0, -1), (-t, 0, 1)]]
    faces = [(0, 11, 5), (0, 5, 1), (0, 1, 7), (0, 7, 10), (0, 10, 11),
             (1, 5, 9), (5, 11, 4), (11, 10, 2), (10, 7, 6), (7, 1, 8),
             (3, 9, 4), (3, 4, 2), (3, 2, 6), (3, 6, 8), (3, 8, 9),
             (4, 9, 5), (2, 4, 11), (6, 2, 10), (8, 6, 7), (9, 8, 1)]
    for _ in range(subdivisions):
        cache: dict[tuple[int, int], int] = {}

        def mid(a: int, b: int) -> int:
            key = (min(a, b), max(a, b))
            if key not in cache:
                verts.append(lib.norm(lib.lerp(verts[a], verts[b], 0.5)))
                cache[key] = len(verts) - 1
            return cache[key]

        new = []
        for a, b, c in faces:
            ab, bc, ca = mid(a, b), mid(b, c), mid(c, a)
            new += [(a, ab, ca), (b, bc, ab), (c, ca, bc), (ab, bc, ca)]
        faces = new
    # Wind every face counter-clockwise seen from outside.
    out = []
    for a, b, c in faces:
        n = lib.cross(lib.sub(verts[b], verts[a]), lib.sub(verts[c], verts[a]))
        out.append((a, b, c) if lib.dot(n, verts[a]) > 0.0 else (a, c, b))
    return verts, out


def box_uv(p: Vec, n: Vec, tile: float) -> tuple[float, float]:
    ax, ay, az = abs(n[0]), abs(n[1]), abs(n[2])
    if ay >= ax and ay >= az:
        return (p[0] / tile, p[2] / tile)
    if ax >= az:
        return (p[2] / tile, -p[1] / tile)
    return (p[0] / tile, -p[1] / tile)


def face_normal(a: Vec, b: Vec, c: Vec) -> Vec:
    return lib.norm(lib.cross(lib.sub(b, a), lib.sub(c, a)))


def mesh_to_builder(name: str, verts: list[Vec], faces: list[tuple[int, int, int]],
                    tile: float) -> lib.Builder:
    b = lib.Builder(name)
    for v in verts:
        b.vert(v)
    for f in faces:
        n = face_normal(verts[f[0]], verts[f[1]], verts[f[2]])
        b.face(list(f), [box_uv(verts[i], n, tile) for i in f])
    return b


# ----- rocks ------------------------------------------------------------------------------------


def rock(name: str, seed: int, size: Vec, subdivisions: int = 4, bumps: float = 0.22,
         frequency: float = 1.6, cuts: int = 7, cut_depth: float = 0.78, strata: float = 0.0,
         strata_count: float = 6.0, flat_base: float = -0.35, tile: float = 2.0,
         stretch: float = 1.0) -> lib.Builder:
    """A sculpted rock `size` metres across (x, y, z), its base at y = 0 and its middle on the
    vertical axis. `flat_base` is where (as a fraction of the half height, below the middle) it
    is cut flat to sit on the ground; the cut face stays, under the ground. A `stretch` below one
    draws the noise out vertically, into the flutes of jointed volcanic rock."""
    verts, faces = icosphere(subdivisions)
    sx, sy, sz = size[0] * 0.5, size[1] * 0.5, size[2] * 0.5
    # Chisel first: planes facing outward a random way, each cutting off what lies beyond it,
    # so the stone has its broad fractured faces...
    out = list(verts)
    for k in range(cuts):
        theta = lib.hash01(seed, 31, k) * math.tau
        phi = math.acos(1.0 - 2.0 * (0.15 + 0.7 * lib.hash01(seed, 37, k)))
        n = (math.sin(phi) * math.cos(theta), math.cos(phi), math.sin(phi) * math.sin(theta))
        depth = cut_depth + 0.15 * lib.hash01(seed, 41, k)
        for i, p in enumerate(out):
            over = lib.dot(p, n) - depth
            if over > 0.0:
                out[i] = lib.sub(p, lib.mul(n, over))
    # ... then weather it: fractal noise along the sphere's normal roughens the faces and
    # breaks up the edges between them, and strata ripple the height for the cliffs.
    for i, (v, p) in enumerate(zip(verts, out)):
        q = (v[0] * frequency, v[1] * frequency * stretch, v[2] * frequency)
        d = fbm3(seed, (q[0] + 7.1, q[1] + 3.3, q[2] + 1.7), 5) - 0.5
        r = bumps * 2.0 * d
        if strata > 0.0:
            band = math.sin((v[1] * strata_count + 0.6 * fbm3(seed + 9, q, 2)) * math.pi)
            r += strata * (0.5 + 0.5 * band) ** 3
        out[i] = lib.add(p, lib.mul(v, r))
    # The flat base.
    out = [(p[0], max(p[1], flat_base), p[2]) for p in out]
    low = min(p[1] for p in out)
    placed = [(p[0] * sx, (p[1] - low) * sy, p[2] * sz) for p in out]
    return mesh_to_builder(name, placed, faces, tile)


def round_boulder(name: str, seed: int, radius: float) -> lib.Builder:
    """The rolling boulder: round enough to roll as the ball it collides as, its middle at the
    origin (a dynamic body turns about its middle)."""
    verts, faces = icosphere(3)
    out = []
    for v in verts:
        d = fbm3(seed, (v[0] * 1.8 + 2.0, v[1] * 1.8, v[2] * 1.8 + 5.0), 4) - 0.5
        r = radius * (1.0 + 0.16 * d)
        out.append((v[0] * r, v[1] * r, v[2] * r))
    for k in range(4):
        theta = lib.hash01(seed, 31, k) * math.tau
        phi = math.acos(1.0 - 2.0 * lib.hash01(seed, 37, k))
        n = (math.sin(phi) * math.cos(theta), math.cos(phi), math.sin(phi) * math.sin(theta))
        for i, p in enumerate(out):
            over = lib.dot(p, n) - radius * 0.9
            if over > 0.0:
                out[i] = lib.sub(p, lib.mul(n, over))
    return mesh_to_builder(name, out, faces, 1.0)
