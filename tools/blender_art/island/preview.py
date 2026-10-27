"""A look at the island's exported models in Blender, before the engine sees them.

    G:/Blender/blender.exe --background --factory-startup --python tools/blender_art/island/preview.py \\
        -- --export tools/blender_art/island/export --out preview.png [--only a,b] [--size 1600x900]
           [--camera x,y,z --target x,y,z] [--fov 40]

Lines every model up along X (or just `--only` those) and renders one frame with the Workbench
engine, back faces culled and the embedded textures shown, so a face wound the wrong way shows as
a hole and a cut-out leaf as a leaf. Positions are in the engine's frame (y up).
"""

from __future__ import annotations

import math
import os
import sys

import bpy
from mathutils import Vector


def parse() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    opts = {"fov": "40", "size": "1600x900", "only": ""}
    for i in range(0, len(argv), 2):
        opts[argv[i].lstrip("-")] = argv[i + 1]
    return opts


def main() -> None:
    o = parse()
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    names = sorted(n[:-4] for n in os.listdir(o["export"]) if n.endswith(".glb"))
    if o["only"]:
        names = [n for n in names if n in o["only"].split(",")]
    x = 0.0
    lo = Vector((1e9, 1e9, 1e9))
    hi = Vector((-1e9, -1e9, -1e9))
    # Models whose names share a stem before "_" and are parts of one thing (the lighthouse's
    # tower, iron and glass) stand together.
    groups: dict[str, list[str]] = {}
    for name in names:
        key = "lighthouse" if name.startswith("lighthouse_") else name
        groups.setdefault(key, []).append(name)
    for key, members in groups.items():
        objs = []
        for name in members:
            before = set(bpy.data.objects)
            bpy.ops.import_scene.gltf(filepath=os.path.join(o["export"], name + ".glb"))
            objs += [ob for ob in bpy.data.objects if ob not in before and ob.type == "MESH"]
        xs = [(ob.matrix_world @ Vector(c)).x for ob in objs for c in ob.bound_box]
        width = max(xs) - min(xs)
        for ob in objs:
            ob.location.x += x - min(xs)
        bpy.context.view_layer.update()
        for ob in objs:
            for c in ob.bound_box:
                w = ob.matrix_world @ Vector(c)
                lo = Vector((min(lo.x, w.x), min(lo.y, w.y), min(lo.z, w.z)))
                hi = Vector((max(hi.x, w.x), max(hi.y, w.y), max(hi.z, w.z)))
        x += width + 1.0
    centre = (lo + hi) * 0.5
    span = max(hi.x - lo.x, (hi.z - lo.z) * 1.8)
    cam_data = bpy.data.cameras.new("cam")
    cam_data.angle_y = math.radians(float(o["fov"]))
    cam_data.sensor_fit = "VERTICAL"
    cam_data.clip_end = 5000
    cam = bpy.data.objects.new("cam", cam_data)
    bpy.context.scene.collection.objects.link(cam)
    if "camera" in o:
        c = [float(v) for v in o["camera"].split(",")]
        t = [float(v) for v in o["target"].split(",")]
        cam.location = Vector((c[0], -c[2], c[1]))
        target = Vector((t[0], -t[2], t[1]))
    else:
        cam.location = centre + Vector((0.0, -span * 0.75, span * 0.25))
        target = centre
    cam.rotation_euler = (target - cam.location).to_track_quat("-Z", "Y").to_euler()
    scene = bpy.context.scene
    scene.camera = cam
    scene.render.engine = "BLENDER_WORKBENCH"
    scene.display.shading.light = "STUDIO"
    scene.display.shading.color_type = "TEXTURE"
    scene.display.shading.show_backface_culling = True
    scene.display.shading.show_shadows = True
    w, h = (int(v) for v in o["size"].split("x"))
    scene.render.resolution_x, scene.render.resolution_y = w, h
    scene.render.filepath = os.path.abspath(o["out"])
    bpy.ops.render.render(write_still=True)


main()
