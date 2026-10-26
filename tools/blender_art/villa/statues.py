"""The statues on the pediments and beside the stairs, simplified.

La Rotonda's pediments carry a figure at the apex and one at each corner, and more stand on
the walls that flank each flight of steps. These are not copies of any of them: each is a
draped standing figure modelled as a clay sketch would be, out of metaballs -- a robe, a
torso, a head, two arms and the folds of a mantle -- whose surface Blender extracts, smooths
and thins to a triangle budget. Three poses are made, and the villa uses them in turn.

Each is about two metres tall standing on its own origin, and is cooked as virtual geometry.
"""

from __future__ import annotations

import math

# (kind, centre, radius, size or rotation extras); positions in metres in the engine's frame
# (x right, y up, z towards the viewer), the figure facing +Z.
Ball = tuple[str, tuple[float, float, float], float, tuple[float, float, float]]


def figure(arm_left: list[tuple[float, float, float]], arm_right: list[tuple[float, float, float]],
           lean: float, head_turn: float, extras: list[Ball]) -> list[Ball]:
    """A draped figure: robe to the ground, hips, torso, shoulders, neck and head, two arms
    along the given joints (shoulder, elbow, hand), and a mantle across the body."""
    out: list[Ball] = []
    # The robe, widening to the hem, with the weight on one leg.
    for i, (y, r) in enumerate([(0.12, 0.30), (0.35, 0.27), (0.6, 0.25), (0.85, 0.235),
                                (1.05, 0.22)]):
        out.append(("ELLIPSOID", (lean * (1.05 - y) * 0.2, y, 0.0), r, (1.0, 0.75, 0.9)))
    # Folds down the robe: long thin capsules, a little proud.
    for k in range(7):
        a = -1.2 + k * 0.4
        x = math.sin(a) * 0.26
        z = math.cos(a) * 0.2
        out.append(("CAPSULE", (x, 0.45, z), 0.045, (0.42, 0.0, 0.0)))
    out.append(("ELLIPSOID", (0.0, 1.12, 0.0), 0.2, (1.0, 0.7, 0.75)))   # hips
    out.append(("ELLIPSOID", (0.0, 1.36, 0.0), 0.2, (0.95, 1.05, 0.7)))  # chest
    out.append(("CAPSULE", (0.0, 1.53, -0.01), 0.085, (0.2, 0.0, 0.0)))  # shoulders
    out.append(("BALL", (0.0, 1.64, 0.0), 0.06, (1, 1, 1)))              # neck
    hx = math.sin(head_turn) * 0.02
    out.append(("ELLIPSOID", (hx, 1.79, 0.01), 0.105, (0.9, 1.15, 1.0)))  # head
    out.append(("ELLIPSOID", (hx, 1.86, -0.03), 0.09, (1.0, 0.8, 1.0)))   # hair
    for arm in (arm_left, arm_right):
        for (a, c) in zip(arm[:-1], arm[1:]):
            steps = 6
            for s in range(steps + 1):
                t = s / steps
                p = (a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t, a[2] + (c[2] - a[2]) * t)
                out.append(("BALL", p, 0.058 - 0.012 * t, (1, 1, 1)))
        out.append(("ELLIPSOID", arm[-1], 0.05, (0.8, 1.2, 0.6)))  # hand
    # The mantle: a sash from the left shoulder across to the right hip.
    for s in range(9):
        t = s / 8
        p = (-0.16 + 0.34 * t, 1.5 - 0.42 * t, 0.12 - 0.02 * math.sin(t * math.pi))
        out.append(("BALL", p, 0.07, (1, 1, 1)))
    out.extend(extras)
    return out


POSES = {
    # A figure with a raised right arm and a staff in the left hand.
    "statue_a": figure(
        arm_left=[(-0.24, 1.52, 0.0), (-0.32, 1.22, 0.06), (-0.3, 1.0, 0.16)],
        arm_right=[(0.24, 1.52, 0.0), (0.38, 1.8, 0.04), (0.44, 2.06, 0.06)],
        lean=0.4, head_turn=0.4,
        extras=[("CAPSULE", (-0.3, 0.95, 0.18), 0.022, (1.0, 0.0, 0.0))]),
    # A figure holding a wreath before her.
    "statue_b": figure(
        arm_left=[(-0.24, 1.52, 0.0), (-0.3, 1.26, 0.14), (-0.12, 1.2, 0.3)],
        arm_right=[(0.24, 1.52, 0.0), (0.3, 1.26, 0.14), (0.12, 1.2, 0.3)],
        lean=-0.3, head_turn=-0.2,
        extras=[("BALL", (0.12 * math.cos(a), 1.2, 0.34 + 0.12 * math.sin(a)), 0.035, (1, 1, 1))
                for a in [k * math.tau / 12 for k in range(12)]]),
    # A figure with one hand on the hip and the other resting on a tablet.
    "statue_c": figure(
        arm_left=[(-0.24, 1.52, 0.0), (-0.4, 1.3, -0.02), (-0.2, 1.12, 0.06)],
        arm_right=[(0.24, 1.52, 0.0), (0.3, 1.25, 0.1), (0.34, 1.0, 0.16)],
        lean=0.25, head_turn=0.1,
        extras=[("CUBE", (0.36, 0.86, 0.2), 0.05, (0.9, 2.6, 0.5))]),
}


def build(name: str, triangles: int):
    """Makes the statue as a Blender mesh object: metaballs, their surface, a little
    smoothing, then a decimation to `triangles`."""
    import bpy

    from lib import to_blender

    mb = bpy.data.metaballs.new(name + "_mb")
    mb.resolution = 0.012
    mb.render_resolution = 0.012
    mb.threshold = 0.6
    for kind, centre, radius, size in POSES[name]:
        el = mb.elements.new(type=kind)
        el.co = to_blender(centre)
        el.radius = radius * 1.6
        el.stiffness = 2.0
        # An ellipsoid's sizes are scales on the radius; a capsule's is the half length of its
        # middle, in metres.
        if kind == "ELLIPSOID":
            el.size_x = size[0]
            el.size_y = size[2]
            el.size_z = size[1]
        elif kind == "CAPSULE":
            el.size_x = max(size[0], 0.01)
            # A capsule lies along the element's X; stand the folds and the staff upright.
            el.rotation = (0.7071068, 0.0, 0.7071068, 0.0)
        elif kind == "CUBE":
            # A cube's sizes are its half extents in metres; these are given in radii.
            el.size_x = size[0] * radius
            el.size_y = size[2] * radius
            el.size_z = size[1] * radius
    obj = bpy.data.objects.new(name + "_meta", mb)
    bpy.context.scene.collection.objects.link(obj)
    depsgraph = bpy.context.evaluated_depsgraph_get()
    evaluated = obj.evaluated_get(depsgraph)
    mesh = bpy.data.meshes.new_from_object(evaluated)
    mesh.name = name
    statue = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(statue)
    bpy.data.objects.remove(obj, do_unlink=True)

    smooth = statue.modifiers.new("smooth", "SMOOTH")
    smooth.factor = 0.5
    smooth.iterations = 4
    faces = len(mesh.polygons)
    tris = sum(len(p.vertices) - 2 for p in mesh.polygons)
    if tris > triangles:
        dec = statue.modifiers.new("decimate", "DECIMATE")
        dec.ratio = triangles / tris
    from lib import apply_modifiers

    apply_modifiers(statue)
    statue.data.polygons.foreach_set("use_smooth", [True] * len(statue.data.polygons))
    # Planar UVs from the front, a metre to the image: the stone tiles over them.
    uv = statue.data.uv_layers.new(name="UVMap")
    coords = []
    verts = statue.data.vertices
    for loop in statue.data.loops:
        co = verts[loop.vertex_index].co
        coords.extend((co.x + co.y * 0.5, co.z))
    uv.data.foreach_set("uv", coords)
    return statue, faces
